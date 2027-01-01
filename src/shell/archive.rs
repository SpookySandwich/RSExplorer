//! Archive entries have parsing names, not filesystem paths. Pass the original
//! Shell identities to the open handler and the clipboard. Never manufacture
//! CF_HDROP paths, extract to a temp directory, or launch extracted programs.
use super::{GlobalLockGuard, clipboard_format, items, publish_clipboard_formats, shell_error};
use crate::shell::windows_error;
use std::{
    path::{Component, Path, PathBuf},
    slice,
};
use windows::Win32::Foundation::{ERROR_FILE_INVALID, ERROR_INVALID_DATA};
use windows::Win32::System::Com::IDataObject;
use windows::Win32::{
    Foundation::HWND,
    System::{
        Com::{DVASPECT_CONTENT, FORMATETC, STGMEDIUM, TYMED_HGLOBAL},
        Memory::GlobalSize,
        Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_MOVE, ReleaseStgMedium},
    },
    UI::{
        Shell::{
            CFSTR_PREFERREDDROPEFFECT, CFSTR_SHELLIDLIST, SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC,
            SHELLEXECUTEINFOW, ShellExecuteExW,
        },
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

/// Has Windows say what is wrong with an archive that cannot be read. Each kind of folder has
/// words of its own for that, and shows them itself when it is given a window. True once they
/// have been read, and false if there was nothing to say.
pub(crate) fn explain(owner: isize, path: &Path) -> bool {
    use windows::Win32::UI::{
        Shell::{SHCONTF_FOLDERS, SHCONTF_NONFOLDERS},
        WindowsAndMessaging::IsWindow,
    };
    let owner = HWND(owner as *mut _);
    let Some(archive) = crate::listing::sources::archive_root(path)
        .filter(|_| unsafe { IsWindow(Some(owner)).as_bool() })
    else {
        return false;
    };
    let Ok(_apartment) = super::Apartment::ole() else {
        return false;
    };
    let Ok(folder) = super::folder::bind(archive.as_os_str(), "the archive") else {
        return false;
    };
    let flags = SHCONTF_FOLDERS.0 | SHCONTF_NONFOLDERS.0;
    let mut items = None;
    unsafe { folder.EnumObjects(owner, flags as u32, &mut items) }.is_err()
}

/// Windows changes a zip, and reads a cabinet, only through what is dropped on a folder. A file
/// operation has no way into the one, and does not always get out of the other.
pub(super) fn needs_drop(sources: &[PathBuf], destination: &Path) -> bool {
    use crate::listing::sources::archive_root;
    let cabinet = |path: &Path| {
        path.ancestors()
            .skip(1)
            .any(|parent| Format::of(parent) == Format::Cabinet && parent.is_file())
    };
    archive_root(destination).is_some()
        || items::name(destination).is_some()
        || sources.iter().any(|path| cabinet(path))
}

/// Gives files to a folder the way a drop there does. Windows shows how far it is, and removes
/// what was moved once it has it. Answers with where the files will be.
pub(super) fn drop_into(
    data: impl FnOnce() -> Result<IDataObject, String> + Send + 'static,
    sources: &[PathBuf],
    destination: &Path,
    transfer: super::Transfer,
    owner: Option<HWND>,
) -> Result<Vec<PathBuf>, String> {
    use windows::Win32::{
        Foundation::{ERROR_NOT_SUPPORTED, POINTL},
        System::{
            Ole::DROPEFFECT_NONE,
            SystemServices::{MK_CONTROL, MK_LBUTTON, MK_SHIFT},
        },
    };
    let made = sources
        .iter()
        .filter_map(|path| Some(destination.join(path.file_name()?)))
        .collect();
    let destination = destination.to_owned();
    let owner = owner.map(|handle| handle.0 as usize);
    items::ask_and_stay("rsexplorer-archive", items::EXTRACTION, move || {
        let owner = HWND(owner.unwrap_or_default() as *mut _);
        let refused =
            || windows_error(ERROR_NOT_SUPPORTED, "This folder does not take these files");
        let failed = |error| shell_error("Could not add the files", error);
        let data = data()?;
        let folder = super::drag::folder_target(owner, &destination).ok_or_else(refused)?;
        let (key, effect) = match transfer {
            super::Transfer::Copy => (MK_CONTROL, DROPEFFECT_COPY),
            super::Transfer::Move => (MK_SHIFT, DROPEFFECT_MOVE),
        };
        let keys = MK_LBUTTON | key;
        let at = POINTL::default();
        let mut offered = effect;
        unsafe { folder.DragEnter(&data, keys, at, &mut offered) }.map_err(failed)?;
        if offered & effect == DROPEFFECT_NONE {
            let _ = unsafe { folder.DragLeave() };
            return Err(refused());
        }
        let mut result = effect;
        unsafe { folder.Drop(&data, keys, at, &mut result) }.map_err(failed)?;
        Ok((made, (folder, data)))
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Action {
    Open,
    Copy,
    Cut,
    Delete,
    Share,
    Properties,
}

/// Windows has a Shell folder of its own for each of these, and each lets one do other things
/// with what is inside. Measured in File Explorer, build 26300.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Format {
    /// Compressed (zipped) Folder, the only one that can be changed.
    Zip,
    /// Compressed Archive Folder: 7z, tar, rar and what tar is compressed with.
    Archive,
    Cabinet,
}

impl Format {
    pub(crate) fn of(archive: &Path) -> Self {
        match archive.extension() {
            Some(ext) if ext.eq_ignore_ascii_case("zip") => Self::Zip,
            Some(ext) if ext.eq_ignore_ascii_case("cab") => Self::Cabinet,
            _ => Self::Archive,
        }
    }
    /// Cut and Delete.
    pub(crate) fn can_remove(self) -> bool {
        self == Self::Zip
    }
    /// Paste and drops.
    pub(crate) fn takes_files(self) -> bool {
        self == Self::Zip
    }
    pub(crate) fn can_share(self) -> bool {
        self != Self::Cabinet
    }
    pub(crate) fn can_extract_all(self) -> bool {
        self != Self::Cabinet
    }
    pub(crate) fn has_properties(self) -> bool {
        self == Self::Zip
    }
    /// See more has Copy path, which it leaves out where an item has properties.
    pub(crate) fn copies_path(self) -> bool {
        !self.has_properties()
    }
    /// The other two open as a list with columns.
    pub(crate) fn opens_as_tiles(self) -> bool {
        self == Self::Cabinet
    }
}

/// What Windows calls taking the password off a zip, for a folder in one that has none. Its menu
/// always has the row, and Explorer leaves it out.
pub(crate) fn needless_row(folder: &Path) -> Option<String> {
    let zip = folder
        .ancestors()
        .find(|path| path.is_file())
        .filter(|path| Format::of(path) == Format::Zip)?;
    let zip = crate::listing::zip::Zip::open(zip, &Default::default()).ok()??;
    if zip.members().iter().any(|member| member.has_password()) {
        return None;
    }
    super::strings::read("zipfldr,10188")
}

/// Something to act on, and the compressed folder it is inside of. Search results can have
/// files on the disk among them, which have none.
#[derive(Clone, Debug)]
pub(crate) struct Item {
    pub(crate) archive: Option<PathBuf>,
    pub(crate) path: PathBuf,
}

impl Item {
    fn exists(&self) -> bool {
        match &self.archive {
            Some(archive) => archive.is_file() && member(archive, &self.path),
            None => super::shell_path(&self.path).is_ok(),
        }
    }
}

impl Action {
    pub(super) fn execute(self, items: &[Item], owner: Option<HWND>) -> Result<(), String> {
        let paths: Vec<_> = items.iter().map(|item| item.path.clone()).collect();
        let paths = paths.as_slice();
        super::require_items(paths)?;
        if !items.iter().all(Item::exists) {
            return Err(windows_error(
                ERROR_FILE_INVALID,
                "The compressed folder has changed. Refresh and try again",
            ));
        }
        match self {
            Self::Open => {
                let (members, files): (Vec<_>, Vec<_>) =
                    items.iter().partition(|item| item.archive.is_some());
                for item in files {
                    let id = items::parse(&item.path)?;
                    let mut info = SHELLEXECUTEINFOW {
                        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                        hwnd: owner.unwrap_or_default(),
                        fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_NOASYNC,
                        lpIDList: id.0.cast(),
                        nShow: SW_SHOWNORMAL.0,
                        ..Default::default()
                    };
                    unsafe { ShellExecuteExW(&mut info) }
                        .map_err(|err| shell_error("Could not open the compressed item", err))?;
                }
                // ShellExecuteEx reports success for something in an archive and does nothing.
                if members.is_empty() {
                    return Ok(());
                }
                let members = members.iter().map(|item| item.path.clone()).collect();
                items::open_members(members, owner)
            }
            Self::Properties => items::invoke(paths, "properties", owner),
            // Windows asks first: what is deleted from an archive does not go to the bin.
            Self::Delete => items::invoke(paths, "delete", owner),
            Self::Share => super::commands::share(paths),
            Self::Copy => publish(paths, DROPEFFECT_COPY, owner),
            Self::Cut => publish(paths, DROPEFFECT_MOVE, owner),
        }
    }
}

fn member(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root).is_ok_and(|inner| {
        !inner.as_os_str().is_empty()
            && inner.components().all(
                |part| matches!(part,Component::Normal(name) if super::shell_name_is_literal(name)),
            )
    })
}

struct Medium(STGMEDIUM);
impl Drop for Medium {
    fn drop(&mut self) {
        unsafe { ReleaseStgMedium(&mut self.0) }
    }
}

/// Ask the Shell for its CIDA representation, not file data. Publish it
/// eagerly so a background STA needn't stay alive after Copy.
fn publish(paths: &[PathBuf], effect: DROPEFFECT, owner: Option<HWND>) -> Result<(), String> {
    with_formats(paths, effect, |formats| {
        publish_clipboard_formats(formats, owner)
    })
}

fn with_formats(
    paths: &[PathBuf],
    transfer: DROPEFFECT,
    publish: impl FnOnce(&[(u32, &[u8])]) -> windows::core::Result<()>,
) -> Result<(), String> {
    let data = items::data(paths)?;
    let ids = clipboard_format(CFSTR_SHELLIDLIST).map_err(|e| e.to_string())?;
    let effect = clipboard_format(CFSTR_PREFERREDDROPEFFECT).map_err(|e| e.to_string())?;
    let bytes = rendered(&data, ids)?;
    publish(&[(ids, &bytes), (effect, &transfer.0.to_le_bytes())])
        .map_err(|err| shell_error("Could not copy the selected items", err))
}

/// What the Shell says of the items in one format, such as its list of them or their names.
pub(super) fn rendered(data: &IDataObject, format: u32) -> Result<Vec<u8>, String> {
    let format = FORMATETC {
        cfFormat: format as u16,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    };
    let medium = Medium(
        unsafe { data.GetData(&format) }
            .map_err(|err| shell_error("Could not get the selected items", err))?,
    );
    if medium.0.tymed != format.tymed {
        return Err(windows_error(
            ERROR_INVALID_DATA,
            "Windows returned an unexpected clipboard format",
        ));
    }
    let handle = unsafe { medium.0.u.hGlobal };
    let length = unsafe { GlobalSize(handle) };
    if length == 0 || length > isize::MAX as usize {
        return Err(windows_error(
            ERROR_INVALID_DATA,
            "Windows returned an invalid selection",
        ));
    }
    let lock = GlobalLockGuard::new(handle).map_err(|e| e.to_string())?;
    Ok(unsafe { slice::from_raw_parts(lock.ptr, length) }.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_members_search_and_copy_round_trip_in_memory() {
        use crate::{listing, search, shell};
        use windows::Win32::{
            System::Com::{IDataObject, STGMEDIUM_0},
            UI::Shell::SHCreateDataObject,
        };
        let _apartment = shell::Apartment::ole().unwrap();
        let base =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/compressed-folder.zip");
        let base = PathBuf::from(base.to_str().unwrap().replace('/', r"\"));
        let cancel = false.into();
        let (entries, source) =
            listing::read_folder(&base, Default::default(), &cancel, false, None).unwrap();
        assert_eq!(source.archive(), Some(base.as_path()));
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name(), "notes");
        assert_eq!(entries[1].size, Some(14));
        let found = search::find(
            (&base, &source),
            "チェック",
            &Default::default(),
            false,
            &cancel,
            None,
            Default::default(),
        )
        .unwrap();
        assert_eq!(found.entries.len(), 1);
        assert_eq!(found.entries[0].path, base.join(r"notes\チェック.txt"));
        assert_eq!(found.entries[0].size, Some(29));

        // Use a new IDataObject instead of the session clipboard. The provider
        // which populated the formats is released before reading the selection.
        let data: IDataObject = unsafe { SHCreateDataObject(None, None, None) }.unwrap();
        let paths = entries
            .iter()
            .map(|row| row.path.clone())
            .collect::<Vec<_>>();
        with_formats(&paths, DROPEFFECT_COPY, |formats| {
            for &(id, bytes) in formats {
                let format = FORMATETC {
                    cfFormat: id as u16,
                    dwAspect: DVASPECT_CONTENT.0,
                    lindex: -1,
                    tymed: TYMED_HGLOBAL.0 as u32,
                    ..Default::default()
                };
                let block = shell::GlobalBlock::from_bytes(bytes)?;
                let medium = STGMEDIUM {
                    tymed: format.tymed,
                    u: STGMEDIUM_0 { hGlobal: block.0 },
                    ..Default::default()
                };
                unsafe { data.SetData(&format, &medium, true) }?;
                std::mem::forget(block);
            }
            Ok(())
        })
        .unwrap();
        // Nothing here moves anything. Only a zip can be asked to give up what is in it.
        assert!(shell::shell_clipboard_items(&data, shell::Transfer::Move).is_ok());
        let items = shell::shell_clipboard_items(&data, shell::Transfer::Copy).unwrap();
        assert_eq!(items.len(), 2);
        let destination =
            std::env::temp_dir().join(format!("rsexplorer-compressed-{}", std::process::id()));
        std::fs::create_dir(&destination).unwrap();
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _scratch = Scratch(destination.clone());
        let result =
            shell::transfer_files(&items, &destination, shell::Transfer::Copy, None).unwrap();
        assert_eq!(result.len(), 2);
        for file in ["top.txt", "notes/チェック.txt"] {
            assert_eq!(
                std::fs::read_to_string(destination.join(file)).unwrap(),
                format!("sample {file}")
            );
        }
    }

    #[test]
    fn a_file_and_a_member_are_copied_together() {
        use crate::{listing::zip::tests::Scratch, shell};
        use windows::Win32::{System::Com::IDataObject, UI::Shell::SHCreateDataObject};
        let _apartment = shell::Apartment::ole().unwrap();
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/compressed-folder.zip");
        let scratch = Scratch::new("archive-copy");
        let archive = scratch.0.join("pack.zip");
        std::fs::copy(fixture, &archive).unwrap();
        let file = scratch.0.join("plain.txt");
        std::fs::write(&file, "plain").unwrap();
        let items = [
            Item {
                archive: Some(archive.clone()),
                path: archive.join(r"notes\チェック.txt"),
            },
            Item {
                archive: None,
                path: file,
            },
        ];
        assert!(items.iter().all(Item::exists));
        assert!(items::opens(&items[0].path));
        let data: IDataObject = unsafe { SHCreateDataObject(None, None, None) }.unwrap();
        let paths = items.clone().map(|item| item.path);
        with_formats(&paths, DROPEFFECT_COPY, |formats| {
            for &(id, bytes) in formats {
                let format = FORMATETC {
                    cfFormat: id as u16,
                    dwAspect: DVASPECT_CONTENT.0,
                    lindex: -1,
                    tymed: TYMED_HGLOBAL.0 as u32,
                    ..Default::default()
                };
                let block = shell::GlobalBlock::from_bytes(bytes)?;
                let medium = STGMEDIUM {
                    tymed: format.tymed,
                    u: windows::Win32::System::Com::STGMEDIUM_0 { hGlobal: block.0 },
                    ..Default::default()
                };
                unsafe { data.SetData(&format, &medium, true) }?;
                std::mem::forget(block);
            }
            Ok(())
        })
        .unwrap();
        let copied = shell::shell_clipboard_items(&data, shell::Transfer::Copy).unwrap();
        let target = scratch.0.join("target");
        std::fs::create_dir(&target).unwrap();
        let made = shell::transfer_files(&copied, &target, shell::Transfer::Copy, None).unwrap();
        assert_eq!(made.len(), 2);
        let read = |name: &str| std::fs::read_to_string(target.join(name)).unwrap();
        assert_eq!(read("チェック.txt"), "sample notes/チェック.txt");
        assert_eq!(read("plain.txt"), "plain");
        // An archive that has gone since cannot be acted on.
        std::fs::remove_file(&archive).unwrap();
        assert!(!items[0].exists());
        assert!(items[1].exists());
    }

    /// Windows goes on with an archive after it has answered.
    fn wait_for(done: impl Fn() -> bool) {
        let start = std::time::Instant::now();
        while !done() {
            assert!(start.elapsed().as_secs() < 15);
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    /// A console program. A release test has no console to share with it, so without this flag
    /// Windows opens a terminal window for it on the user's screen.
    fn hidden(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
        use std::os::windows::process::CommandExt;
        let mut command = std::process::Command::new(program);
        command.creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0);
        command
    }

    /// Makes an archive of `names` with the tar that comes with Windows. `None` without it.
    fn pack(archive: &Path, folder: &Path, names: &[&str]) -> Option<()> {
        let tar = Path::new(&std::env::var_os("SystemRoot")?).join(r"System32\tar.exe");
        hidden(tar)
            .args(["-a", "-c", "-f"])
            .arg(archive)
            .arg("-C")
            .arg(folder)
            .args(names)
            .status()
            .ok()?
            .success()
            .then_some(())
    }

    #[test]
    fn every_kind_of_archive_has_the_columns_and_rights_windows_gives_it() {
        use crate::{
            listing::{self, SortColumn, zip::tests::Scratch},
            shell,
        };
        use windows::Win32::System::SystemServices::{SFGAO_CANDELETE, SFGAO_CANMOVE};
        let _apartment = shell::Apartment::ole().unwrap();
        let scratch = Scratch::new("archive-kinds");
        std::fs::create_dir(scratch.0.join("within")).unwrap();
        std::fs::write(scratch.0.join("text.txt"), "text ".repeat(1000)).unwrap();
        std::fs::write(scratch.0.join(r"within\deep.txt"), "deep").unwrap();
        let read = |archive: &Path| {
            let cancel = false.into();
            listing::read_folder_with(archive, Default::default(), &cancel, false, None, |_| {})
                .unwrap()
        };
        let extra = |listing: &listing::Directory| {
            listing
                .fields
                .iter()
                .filter(|own| matches!(own.field, SortColumn::Property(_)))
                .count()
        };
        for name in ["pack.zip", "pack.7z", "pack.tar"] {
            let archive = scratch.0.join(name);
            if pack(&archive, &scratch.0, &["text.txt", "within"]).is_none() {
                continue;
            }
            let format = Format::of(&archive);
            let listing = read(&archive);
            let names: Vec<_> = listing.entries.iter().map(|entry| entry.name()).collect();
            assert_eq!(names, ["within", "text.txt"], "{name}");
            let text = &listing.entries[1];
            let cells = |label: &str| {
                let own = listing.fields.iter().find(|own| own.label == label);
                own.and_then(|own| text.cell(own.field)).cloned()
            };
            if format == Format::Zip {
                assert_eq!(listing.fields.len(), 9);
                assert_eq!(extra(&listing), 5);
                // The words are Windows' own, so only look for them in English.
                if listing.fields[0].label == "Name" {
                    assert_eq!(cells("Password protected").unwrap().text.as_ref(), "No");
                    let packed = cells("Compressed size").unwrap();
                    assert!(packed.number.is_some_and(|size| (1..5000).contains(&size)));
                    assert_eq!(packed.text.as_ref(), "1 KB");
                    // Windows drops the fraction of what is left, 0.6%, before it subtracts.
                    assert_eq!(cells("Ratio").unwrap().number, Some(100));
                }
            } else {
                assert_eq!(extra(&listing), 0, "{name}");
                assert!(listing.fields.iter().all(|own| own.shown), "{name}");
            }
            // What is offered must be what the folder of that kind lets anyone do.
            let item = shell::shell_item(&text.path).unwrap();
            let rights = SFGAO_CANDELETE | SFGAO_CANMOVE;
            let can = unsafe { item.GetAttributes(rights) }
                .unwrap()
                .contains(rights);
            assert_eq!(can, format.can_remove(), "{name}");
        }
        // A cabinet lists what is in its folders along with the rest.
        let cabinet = scratch.0.join("pack.cab");
        let list = scratch.0.join("pack.ddf");
        let lines = [
            ".Set CabinetNameTemplate=pack.cab",
            &format!(".Set DiskDirectory1={}", scratch.0.display()),
            ".Set Cabinet=on",
            &format!("\"{}\"", scratch.0.join("text.txt").display()),
            ".Set DestinationDir=within",
            &format!("\"{}\"", scratch.0.join(r"within\deep.txt").display()),
        ];
        std::fs::write(&list, lines.join("\r\n")).unwrap();
        let made = hidden("makecab")
            .current_dir(&scratch.0)
            .arg("/F")
            .arg(&list)
            .stdout(std::process::Stdio::null())
            .status();
        if made.is_ok_and(|status| status.success()) {
            let listing = read(&cabinet);
            let paths: Vec<_> = listing.entries.iter().map(|e| e.path.clone()).collect();
            assert_eq!(
                paths,
                [cabinet.join(r"within\deep.txt"), cabinet.join("text.txt")]
            );
            assert_eq!(listing.entries[0].name(), "deep.txt");
            let folder = listing.entries[0].cell(SortColumn::Folder).unwrap();
            assert_eq!(folder.text.as_ref(), r"within\");
            assert!(listing.entries[1].cell(SortColumn::Folder).is_none());
            let deep = Item {
                archive: Some(cabinet),
                path: paths[0].clone(),
            };
            assert!(deep.exists());
            // The bytes that would be copied are those of the file in the folder.
            assert!(needs_drop(&paths[..1], &scratch.0));
            let file = paths[..1].to_vec();
            let data = items::data(&file).unwrap();
            assert!(shell::shell_clipboard_items(&data, shell::Transfer::Copy).is_ok());
            let data = move || items::data(&file);
            let out = scratch.0.join("out");
            std::fs::create_dir(&out).unwrap();
            let made = drop_into(data, &paths[..1], &out, shell::Transfer::Copy, None).unwrap();
            wait_for(|| std::fs::read_to_string(&made[0]).is_ok_and(|text| text == "deep"));
        }
    }

    #[test]
    fn files_go_into_a_zip_and_into_no_other_archive() {
        use crate::{listing::zip::tests::Scratch, shell};
        let _apartment = shell::Apartment::ole().unwrap();
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/compressed-folder.zip");
        let scratch = Scratch::new("archive-paste");
        let archive = scratch.0.join("pack.zip");
        std::fs::copy(fixture, &archive).unwrap();
        let names = |folder: &Path| {
            let cancel = false.into();
            let (entries, _) =
                crate::listing::read_folder(folder, Default::default(), &cancel, false, None)
                    // It cannot be read while Windows writes it.
                    .unwrap_or_default();
            let names: Vec<_> = entries.iter().map(|e| e.name().to_owned()).collect();
            names
        };
        let give = |name: &str, folder: &Path, transfer| {
            let file = scratch.0.join(name);
            std::fs::write(&file, name).unwrap();
            let files = [file.clone()];
            assert!(needs_drop(&files, folder));
            let given = files.clone();
            let data = move || items::data(&given);
            (file, drop_into(data, &files, folder, transfer, None))
        };
        let (file, made) = give("copied.txt", &archive, shell::Transfer::Copy);
        assert_eq!(made.unwrap(), [archive.join("copied.txt")]);
        wait_for(|| names(&archive).contains(&"copied.txt".to_owned()));
        assert!(file.exists());
        let notes = archive.join("notes");
        let (file, made) = give("moved.txt", &notes, shell::Transfer::Move);
        assert_eq!(made.unwrap(), [notes.join("moved.txt")]);
        wait_for(|| !file.exists());
        assert_eq!(names(&archive), ["notes", "copied.txt", "top.txt"]);
        assert!(names(&notes).contains(&"moved.txt".to_owned()));
        let other = scratch.0.join("pack.7z");
        if pack(&other, &scratch.0, &["copied.txt"]).is_some() {
            let (file, made) = give("refused.txt", &other, shell::Transfer::Move);
            assert!(made.is_err() && file.exists());
        }
    }

    #[test]
    fn a_member_that_was_cut_leaves_the_archive() {
        use crate::{listing::zip::tests::Scratch, shell};
        let _apartment = shell::Apartment::ole().unwrap();
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/compressed-folder.zip");
        let scratch = Scratch::new("archive-cut");
        let archive = scratch.0.join("pack.zip");
        std::fs::copy(fixture, &archive).unwrap();
        let data = items::data(&[archive.join("top.txt")]).unwrap();
        let cut = shell::shell_clipboard_items(&data, shell::Transfer::Move).unwrap();
        let made = shell::transfer_files(&cut, &scratch.0, shell::Transfer::Move, None).unwrap();
        assert_eq!(made, [scratch.0.join("top.txt")]);
        assert_eq!(std::fs::read_to_string(&made[0]).unwrap(), "sample top.txt");
        let cancel = false.into();
        let (left, _) =
            crate::listing::read_folder(&archive, Default::default(), &cancel, false, None)
                .unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].name(), "notes");
    }

    #[test]
    fn archive_commands_require_descendants_of_the_same_file() {
        let archive = Path::new(r"C:\data\Folder.zip");
        assert!(member(archive, &archive.join(r"part\item.txt")));
        for path in [
            archive.into(),
            archive.join(r"..\escape"),
            archive.join("NUL"),
            archive.join("text:stream"),
            PathBuf::from(r"C:\data\Folder.zip2\item"),
        ] {
            assert!(!member(archive, &path));
        }
    }
}
