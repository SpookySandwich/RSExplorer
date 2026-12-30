//! Bind Windows' registered command handlers on the invoking Shell worker.
//! Resolve only a fixed list of commands from the machine's command store.
use crate::locale::{Text, tr, trf};
use crate::shell::windows_error;
use std::{
    fs::{self, OpenOptions},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_NOT_SUPPORTED, ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION,
};
use windows::Win32::{
    System::Com::{CLSCTX_INPROC_SERVER, CLSIDFromString, CoCreateInstance},
    UI::Shell::{ECS_DISABLED, ECS_HIDDEN, IExplorerCommand, IShellItemArray},
};
use windows::core::PCWSTR;
use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Action {
    Zip,
    SevenZip,
    Tar,
    Wizard,
    Extract,
    Undo,
    Redo,
    Phone,
}

impl Action {
    fn key(self) -> &'static str {
        match self {
            Self::Zip => "Windows.CompressTo.Zip",
            Self::SevenZip => "Windows.CompressTo.7z",
            Self::Tar => "Windows.CompressTo.Tar",
            Self::Wizard => "Windows.CompressTo.Wizard",
            Self::Extract => "Windows.CompressedFile.extract",
            Self::Phone => "Windows.SendToMyPhone",
            Self::Undo => "Windows.undo",
            Self::Redo => "Windows.redo",
        }
    }
    fn bind(self) -> Result<IExplorerCommand, String> {
        bind(self.key())
    }
    pub(crate) fn offered(self, paths: &[PathBuf]) -> bool {
        let Ok(_apt) = super::Apartment::ole() else {
            return false;
        };
        let Ok(handler) = self.bind() else {
            return false;
        };
        let Ok(selected) = Self::selection(paths) else {
            return false;
        };
        unsafe { handler.GetState(selected.as_ref(), true) }
            .is_ok_and(|state| state & (ECS_DISABLED.0 | ECS_HIDDEN.0) as u32 == 0)
    }
    fn selection(paths: &[PathBuf]) -> Result<Option<IShellItemArray>, String> {
        (!paths.is_empty())
            .then(|| super::items::array(paths))
            .transpose()
    }
    pub(crate) fn execute(
        self,
        paths: &[PathBuf],
        expected: Option<&str>,
        hwnd: Option<isize>,
    ) -> Result<(), String> {
        super::capture::allow_operation(self.label())?;
        let _running = super::running::Running::start();
        let _apartment = super::Apartment::ole()?;
        if self.history() {
            let live = self.description().ok_or_else(String::new)?;
            if let Some(previous) = expected
                && previous != live
            {
                return Err(String::new());
            }
            let before = Standing::read();
            run(&self.bind()?, None)?;
            before.settle();
            return Ok(());
        } else if paths.is_empty()
            || paths.iter().any(|p| {
                !p.is_absolute()
                    || p.parent().is_none() && crate::listing::paths::wsl_root(p).is_none()
            })
        {
            return Err(windows_error(
                ERROR_FILE_NOT_FOUND,
                "Select a file or folder",
            ));
        }
        if self == Self::Zip {
            return send_to(paths, "ZFSendToTarget");
        }
        if self == Self::Extract {
            let owner = hwnd
                .map(|raw| windows::Win32::Foundation::HWND(raw as *mut _))
                .filter(|owner| unsafe {
                    windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(*owner)).as_bool()
                });
            return super::items::invoke(paths, "extract", owner);
        }
        run(&self.bind()?, Self::selection(paths)?.as_ref())
    }
}

/// The archives in a folder with the names that one of these items can have, to find the one a
/// command adds. The command does not say what it made, and can still be at it when it returns.
pub(crate) struct Archives {
    folder: PathBuf,
    extension: &'static str,
    /// Windows names an archive after one of the items in it.
    names: Vec<String>,
    known: Vec<PathBuf>,
}

impl Archives {
    /// Those where an archive of these items will be, if the action makes one by itself.
    pub(crate) fn beside(paths: &[PathBuf], action: Action) -> Option<Self> {
        let extension = match action {
            Action::Zip => "zip",
            Action::SevenZip => "7z",
            Action::Tar => "tar",
            Action::Wizard | Action::Extract | Action::Undo | Action::Redo | Action::Phone => {
                return None;
            }
        };
        let names = paths
            .iter()
            .flat_map(|path| [path.file_name(), path.file_stem()])
            .flatten()
            .map(|name| name.to_string_lossy().to_lowercase())
            .collect();
        let mut archives = Self {
            folder: paths.first()?.parent()?.to_owned(),
            extension,
            names,
            known: Vec::new(),
        };
        archives.known = archives.arrived();
        Some(archives)
    }

    fn fits(&self, path: &Path) -> bool {
        let Some(name) = path.file_stem().map(|name| name.to_string_lossy()) else {
            return false;
        };
        // "Report (2)" is what Windows makes of a name that is taken.
        let first = name
            .strip_suffix(')')
            .and_then(|name| name.rsplit_once(" ("))
            .filter(|(_, number)| number.parse::<u32>().is_ok())
            .map(|(first, _)| first.to_lowercase());
        path.extension()
            .is_some_and(|found| found.eq_ignore_ascii_case(self.extension))
            && (self.names.contains(&name.to_lowercase())
                || first.is_some_and(|first| self.names.contains(&first)))
    }

    fn arrived(&self) -> Vec<PathBuf> {
        let entries = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        entries
            .map(|entry| entry.path())
            .filter(|path| self.fits(path) && !self.known.contains(path))
            .collect()
    }

    /// The new one, once it is whole and can be given another name. None if it does not come
    /// soon, or if nobody can tell which one it is.
    pub(crate) fn added(self) -> Option<PathBuf> {
        const SOON: Duration = Duration::from_secs(3);
        const DONE: Duration = Duration::from_secs(30 * 60);
        let start = Instant::now();
        let path = loop {
            let mut new = self.arrived();
            match new.len() {
                0 if start.elapsed() < SOON => {}
                1 => break new.pop()?,
                _ => return None,
            }
            super::items::handle_messages(Duration::from_millis(100));
        };
        let mut pause = Duration::from_millis(50);
        loop {
            match open_whole(&path) {
                Ok(_) => return Some(path),
                Err(error)
                    if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION.0 as i32)
                        && start.elapsed() < DONE => {}
                Err(_) => return None,
            }
            super::items::handle_messages(pause);
            pause = (pause * 2).min(Duration::from_secs(1));
        }
    }
}

/// Opens a file only if nobody is writing to it any more.
fn open_whole(path: &Path) -> std::io::Result<fs::File> {
    use windows::Win32::Storage::FileSystem::{DELETE, FILE_GENERIC_READ, FILE_SHARE_READ};
    OpenOptions::new()
        .access_mode((FILE_GENERIC_READ | DELETE).0)
        .share_mode(FILE_SHARE_READ.0)
        .open(path)
}
/// What Windows says of Undo and Redo, which every program shares.
#[derive(PartialEq, Eq)]
struct Standing {
    ready: bool,
    words: [Option<String>; 2],
}

impl Standing {
    fn read() -> Self {
        let words = [Action::Undo, Action::Redo].map(|action| action.words().ok());
        Self {
            ready: words.iter().flatten().any(|(ready, _)| *ready),
            words: words.map(|words| words.and_then(|(_, words)| words)),
        }
    }

    /// Both are off while something is undone, though there is something to undo.
    fn busy(&self) -> bool {
        !self.ready && self.words.iter().any(Option::is_some)
    }

    /// Waits until Windows is done with what was asked after this was read. It undoes on a thread
    /// of its own after the command has returned. If the process ended before that thread, Undo
    /// would stay off in every program until the user signs in again.
    fn settle(&self) {
        let start = Instant::now();
        let mut started = false;
        loop {
            std::thread::sleep(Duration::from_millis(50));
            let now = Self::read();
            if now.busy() {
                started = true;
            } else if started || now != *self || start.elapsed() > Duration::from_secs(1) {
                return;
            }
        }
    }
}

impl Action {
    /// Runs it on items that only their own folder can name, such as recycled files.
    pub(crate) fn run_on(self, items: &IShellItemArray) -> Result<(), String> {
        run(&self.bind()?, Some(items))
    }
}

/// Runs a command by the name Windows keeps it under.
pub(crate) fn run_stored(command: &str, paths: &[PathBuf]) -> Result<(), String> {
    run(&bind(command)?, Action::selection(paths)?.as_ref())
}

/// Hands items to another app that only their own folder can name.
pub(crate) fn share_on(items: &IShellItemArray) -> Result<(), String> {
    run(&bind("Windows.ModernShare")?, Some(items))
}

fn bind(command: &str) -> Result<IExplorerCommand, String> {
    let path =
        format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\CommandStore\shell\{command}");
    let class: String = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(path)
        .and_then(|key| key.get_value("ExplorerCommandHandler"))
        .map_err(|e| e.to_string())?;
    let name = class.encode_utf16().chain([0]).collect::<Vec<_>>();
    let id = unsafe { CLSIDFromString(PCWSTR(name.as_ptr())) }.map_err(|e| e.to_string())?;
    unsafe { CoCreateInstance(&id, None, CLSCTX_INPROC_SERVER) }.map_err(|e| e.to_string())
}

fn run(handler: &IExplorerCommand, selected: Option<&IShellItemArray>) -> Result<(), String> {
    let state = unsafe { handler.GetState(selected, true) }.map_err(|e| e.to_string())?;
    if state & (ECS_DISABLED.0 | ECS_HIDDEN.0) as u32 != 0 {
        return Err(windows_error(
            ERROR_NOT_SUPPORTED,
            "Windows has disabled this command for the selection",
        ));
    }
    unsafe { handler.Invoke(selected, None) }.map_err(|e| e.to_string())
}

/// The command bar's Share. It takes Shell items, so what is inside a compressed folder can be
/// shared too. The caller has an apartment.
pub(super) fn share(paths: &[PathBuf]) -> Result<(), String> {
    run(
        &bind("Windows.ModernShare")?,
        Action::selection(paths)?.as_ref(),
    )
}

/// Both send-to handlers accept a Shell data object. This also preserves
/// files selected from different directories in search results.
fn receiver(extension: &str) -> Result<windows::Win32::System::Ole::IDropTarget, String> {
    use windows::Win32::UI::Shell::{BHID_SFUIObject, FOLDERID_SendTo};
    let folder = crate::listing::known_folder(&FOLDERID_SendTo).ok_or_else(|| {
        windows_error(
            ERROR_PATH_NOT_FOUND,
            "Could not locate the Windows SendTo folder",
        )
    })?;
    let target = std::fs::read_dir(folder)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|file| file.path())
        .find(|file| {
            file.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
        })
        .ok_or_else(|| {
            windows_error(
                ERROR_PATH_NOT_FOUND,
                "The Windows Send to destination is unavailable",
            )
        })?;
    let item = super::shell_item(&target)?;
    unsafe { item.BindToHandler(None, &BHID_SFUIObject) }.map_err(|e| e.to_string())
}

fn send_to(paths: &[PathBuf], extension: &str) -> Result<(), String> {
    use windows::Win32::{
        Foundation::POINTL,
        System::{Ole::DROPEFFECT_COPY, SystemServices::MK_LBUTTON},
    };
    let receiver = receiver(extension)?;
    let items = super::items::data(paths)?;
    let mut effect = DROPEFFECT_COPY;
    let origin = POINTL::default();
    unsafe { receiver.DragEnter(&items, MK_LBUTTON, origin, &mut effect) }
        .map_err(|e| e.to_string())?;
    if effect.0 & DROPEFFECT_COPY.0 == 0 {
        unsafe {
            let _ = receiver.DragLeave();
        }
        return Err(windows_error(
            ERROR_NOT_SUPPORTED,
            "The destination does not accept this selection",
        ));
    }
    effect = DROPEFFECT_COPY;
    unsafe { receiver.Drop(&items, MK_LBUTTON, origin, &mut effect) }.map_err(|e| e.to_string())
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct History {
    pub(crate) undo: Option<String>,
    pub(crate) redo: Option<String>,
}

impl History {
    pub(crate) fn current() -> Self {
        let Ok(_apartment) = super::Apartment::ole() else {
            return Self::default();
        };
        Self {
            undo: Action::Undo.description(),
            redo: Action::Redo.description(),
        }
    }

    pub(crate) fn description(&self, action: Action) -> Option<&str> {
        match action {
            Action::Undo => self.undo.as_deref(),
            Action::Redo => self.redo.as_deref(),
            _ => None,
        }
    }
}

/// Windows describes Undo as "Undo Rename (Ctrl+Z)", in its own language. The
/// menus show the shortcut in a column of its own.
pub(crate) fn without_shortcut(description: &str) -> &str {
    description
        .strip_suffix(')')
        .and_then(|text| text.rsplit_once('('))
        .filter(|(_, shortcut)| shortcut.contains('+'))
        .map_or(description, |(text, _)| text.trim_end())
}

impl Action {
    pub(crate) const ARCHIVES: [Self; 4] = [Self::Zip, Self::SevenZip, Self::Tar, Self::Wizard];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Zip => tr(Text::ZipFile),
            Self::SevenZip => tr(Text::SevenZipFile),
            Self::Tar => tr(Text::TarFile),
            Self::Wizard => tr(Text::ArchiveOptions),
            Self::Extract => tr(Text::ExtractAll),
            Self::Phone => tr(Text::SendToPhone),
            Self::Undo => tr(Text::Undo),
            Self::Redo => tr(Text::Redo),
        }
    }

    /// Windows describes the last operation as "Undo Delete of notes.txt (Ctrl+Z)". A menu
    /// has room for "Undo Delete". Other languages put the file elsewhere in the sentence,
    /// so find the operation it names instead of cutting at a word.
    pub(crate) fn concise(self, description: &str) -> String {
        let sentence = without_shortcut(description);
        if let Some((before, _)) = sentence.split_once(" of ") {
            return before.to_owned();
        }
        let named = if self == Self::Undo {
            Text::UndoNamed
        } else {
            Text::RedoNamed
        };
        [
            Text::Delete,
            Text::Rename,
            Text::Move,
            Text::Copy,
            Text::New,
        ]
        .into_iter()
        .filter_map(|operation| Some((sentence.find(tr(operation))?, operation)))
        .min()
        .map_or_else(
            || sentence.to_owned(),
            |(_, operation)| trf(named, &[&tr(operation)]),
        )
    }

    pub(crate) fn history(self) -> bool {
        matches!(self, Self::Undo | Self::Redo)
    }

    fn description(self) -> Option<String> {
        let (ready, words) = self.words().ok()?;
        ready.then(|| words.unwrap_or_else(|| self.label().to_owned()))
    }

    /// Whether it can be chosen, and how Windows describes it.
    fn words(self) -> Result<(bool, Option<String>), String> {
        let cmd = self.bind()?;
        let state = unsafe { cmd.GetState(None, true) }.map_err(|e| e.to_string())?;
        let ready = state & (ECS_DISABLED.0 | ECS_HIDDEN.0) as u32 == 0;
        let tip = unsafe { cmd.GetToolTip(None).or_else(|_| cmd.GetTitle(None)) }
            .ok()
            .and_then(|s| {
                if s.is_null() {
                    return None;
                }
                let result = unsafe { s.to_string() }.ok();
                unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(s.0.cast())) };
                result
            });
        Ok((ready, tip.filter(|s| !s.is_empty())))
    }

    pub(crate) fn handles_archive(path: &std::path::Path) -> bool {
        path.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| archive_types().contains(&e.to_ascii_lowercase()))
    }

    /// Whether Windows offers to extract all of a file. It does for most archives whatever
    /// program opens them, and for the rest only while it opens them itself.
    pub(crate) fn extracts(path: &std::path::Path) -> bool {
        use winreg::{RegKey, enums::HKEY_CLASSES_ROOT};
        static TYPES: std::sync::OnceLock<std::collections::BTreeSet<String>> =
            std::sync::OnceLock::new();
        let types = TYPES.get_or_init(|| {
            let types = RegKey::predef(HKEY_CLASSES_ROOT);
            archive_types()
                .iter()
                .filter(|name| {
                    let handlers =
                        format!(r"SystemFileAssociations\.{name}\shellex\ContextMenuHandlers");
                    types.open_subkey(handlers).is_ok()
                })
                .cloned()
                .collect()
        });
        Self::handles_archive(path)
            && (path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| types.contains(&e.to_ascii_lowercase()))
                || crate::listing::sources::opens_here(path))
    }
}

/// The types Windows opens as folders, which a program can add to. A folder handler for a type
/// is registered with the associations no program can take over.
pub(crate) fn archive_types() -> &'static std::collections::BTreeSet<String> {
    use winreg::{RegKey, enums::HKEY_CLASSES_ROOT};
    static TYPES: std::sync::OnceLock<std::collections::BTreeSet<String>> =
        std::sync::OnceLock::new();
    TYPES.get_or_init(|| {
        let Ok(types) = RegKey::predef(HKEY_CLASSES_ROOT).open_subkey("SystemFileAssociations")
        else {
            return Default::default();
        };
        types
            .enum_keys()
            .flatten()
            .filter(|name| types.open_subkey(format!(r"{name}\CLSID")).is_ok())
            .filter_map(|name| Some(name.strip_prefix('.')?.to_ascii_lowercase()))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_new_archive_is_found_once_it_is_whole() {
        let folder = std::env::temp_dir().join(format!("rsexplorer-made-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("a.txt");
        fs::write(folder.join("old.zip"), "").unwrap();
        let own =
            |file: &PathBuf| Archives::beside(std::slice::from_ref(file), Action::Zip).unwrap();
        let (archives, again) = (own(&file), own(&file));
        assert!(Archives::beside(&[file], Action::Wizard).is_none());
        // One that another command makes meanwhile.
        fs::write(folder.join("b.zip"), "").unwrap();
        let made = folder.join("a (2).ZIP");
        let writing = fs::File::create(&made).unwrap();
        let start = Instant::now();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            drop(writing);
        });
        assert_eq!(archives.added(), Some(made));
        assert!(start.elapsed() >= Duration::from_millis(200));
        writer.join().unwrap();
        // Nobody can tell which of two it is.
        fs::write(folder.join("a.zip"), "").unwrap();
        assert_eq!(again.added(), None);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    #[ignore = "inspects available Windows 11 command handlers on this installation"]
    fn read_only_command_states() {
        let _apartment = super::super::Apartment::ole().unwrap();
        let paths = [std::env::current_dir().unwrap().join("Cargo.toml")];
        for action in [Action::Undo, Action::Redo] {
            if let Some(description) = action.description() {
                assert!(!description.trim().is_empty());
            }
        }
        let selected = Action::selection(&paths).unwrap().unwrap();
        assert_eq!(unsafe { selected.GetCount() }.unwrap(), 1);
        for action in Action::ARCHIVES.into_iter().chain([Action::Phone]) {
            if let Ok(handler) = action.bind() {
                let expected = unsafe { handler.GetState(&selected, true) }
                    .is_ok_and(|state| state & (ECS_DISABLED.0 | ECS_HIDDEN.0) as u32 == 0);
                assert_eq!(action.offered(&paths), expected);
            }
        }
    }
}
