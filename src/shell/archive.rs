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
