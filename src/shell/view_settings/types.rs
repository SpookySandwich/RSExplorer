//! Which of Windows' folder types a folder has, such as Pictures. The type decides how the folder
//! opens and which columns it offers.
use crate::{
    cache::{Records, encode_os},
    listing::{known_folder, paths::same_path},
    shell::{content, items},
};
use std::{
    path::Path,
    sync::{Mutex, OnceLock},
};
use windows::{
    Win32::{
        System::{
            Com::StructuredStorage::IPropertyBag, WindowsProgramming::GetPrivateProfileStringW,
        },
        UI::Shell::{
            FOLDERID_Contacts, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music,
            FOLDERID_Objects3D, FOLDERID_Pictures, FOLDERID_PublicDocuments, FOLDERID_PublicMusic,
            FOLDERID_PublicPictures, FOLDERID_PublicVideos, FOLDERID_SavedSearches,
            FOLDERID_Videos, PropertiesSystem::PSPropertyBag_ReadStr,
        },
    },
    core::{GUID, HSTRING, PCWSTR, w},
};

/// What a scan has found in a folder.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Contents {
    /// The type its files make it.
    pub kind: Option<&'static str>,
    /// Whether a provider such as OneDrive keeps it.
    pub synced: bool,
}

/// The types of folders in a synced place have the same names after this.
pub(super) const SYNCED: &str = "StorageProvider";

type Known = (&'static GUID, &'static str);

/// Folders Windows itself has a type for.
const TYPED: [Known; 4] = [
    (&FOLDERID_Downloads, "Downloads"),
    (&FOLDERID_Contacts, "Contacts"),
    (&FOLDERID_SavedSearches, "Searches"),
    (&FOLDERID_Objects3D, "Pictures"),
];

/// Folders that belong to one of Windows' libraries.
const COLLECTED: [Known; 8] = [
    (&FOLDERID_Documents, "Documents"),
    (&FOLDERID_Music, "Music"),
    (&FOLDERID_Pictures, "Pictures"),
    (&FOLDERID_Videos, "Videos"),
    (&FOLDERID_PublicDocuments, "Documents"),
    (&FOLDERID_PublicMusic, "Music"),
    (&FOLDERID_PublicPictures, "Pictures"),
    (&FOLDERID_PublicVideos, "Videos"),
];

fn one_of(path: &Path, folders: &[Known]) -> Option<String> {
    folders
        .iter()
        .find(|(id, _)| known_folder(id).is_some_and(|known| same_path(&known, path)))
        .map(|&(_, name)| name.to_owned())
}

fn text(read: impl FnOnce(&mut [u16]) -> Option<()>) -> Option<String> {
    let mut value = [0u16; 128];
    read(&mut value)?;
    let length = value.iter().position(|&unit| unit == 0)?;
    (length > 0).then(|| String::from_utf16_lossy(&value[..length]))
}

fn kept(state: Option<&IPropertyBag>, key: PCWSTR) -> Option<String> {
    text(|value| unsafe { PSPropertyBag_ReadStr(state?, key, value) }.ok())
}

/// The type somebody chose in the folder's properties.
fn chosen(state: Option<&IPropertyBag>) -> Option<String> {
    kept(state, w!("FolderType"))
}

/// The type File Explorer had for the folder the last time it was open there.
fn noted(state: Option<&IPropertyBag>) -> Option<String> {
    kept(state, w!("SniffedFolderType"))
}

/// The type a folder's desktop.ini gives it.
fn written(path: &Path) -> Option<String> {
    let file = path.join("desktop.ini");
    if !content::readable(&std::fs::symlink_metadata(&file).ok()?) {
        return None;
    }
    text(|value| {
        let file = HSTRING::from(file.as_path());
        let found = unsafe {
            GetPrivateProfileStringW(
                w!("ViewState"),
                w!("FolderType"),
                PCWSTR::null(),
                Some(value),
                &file,
            )
        };
        (found > 0).then_some(())
    })
}

/// The types RSExplorer itself has found. File Explorer keeps a folder's type when what gave it that
/// type is gone, and so has to remember it. Its own notes are left alone: a new one would take the
/// place of the oldest of the 5000 it has room for. Each type here has beside it what File
/// Explorer had noted then, which tells whether it has seen the folder since.
fn found() -> &'static Mutex<Records> {
    static FOUND: OnceLock<Mutex<Records>> = OnceLock::new();
    FOUND.get_or_init(|| Mutex::new(Records::load(FOUND_FILE)))
}

const FOUND_FILE: &str = "folders.txt";

/// Keeps the type a directory has by what is in it.
pub(super) fn remember(path: &Path, pidl: &items::Pidl, contents: Contents) {
    let Some(kind) = contents.kind.filter(|_| !contents.synced) else {
        return;
    };
    let noted = noted(super::bag(pidl, "Shell").as_ref()).unwrap_or_default();
    let key = encode_os(path.as_os_str());
    let Ok(mut found) = found().lock() else {
        return;
    };
    if (noted != kind || found.get(&key).is_some()) && found.insert(key, format!("{kind}|{noted}"))
    {
        found.save(FOUND_FILE);
    }
}

/// The later of the type RSExplorer found and the one File Explorer has noted.
fn latest(found: Option<&str>, noted: Option<String>) -> Option<String> {
    let own = found
        .and_then(|found| found.split_once('|'))
        .filter(|(_, beside)| *beside == noted.as_deref().unwrap_or_default());
    own.map(|(kind, _)| kind.to_owned()).or(noted)
}

/// What is kept about a folder that is not a directory.
pub(super) fn remembered(pidl: &items::Pidl) -> Option<String> {
    let state = super::bag(pidl, "Shell");
    chosen(state.as_ref()).or_else(|| noted(state.as_ref()))
}

/// The type of a directory. `usable` tells the names a directory can have.
pub(super) fn of(
    path: &Path,
    pidl: &items::Pidl,
    contents: Contents,
    usable: impl Fn(&str) -> bool,
) -> String {
    let state = super::bag(pidl, "Shell");
    let given = || {
        chosen(state.as_ref())
            .filter(|name| usable(name))
            .or_else(|| one_of(path, &TYPED))
            .or_else(|| written(path).filter(|name| usable(name)))
    };
    decide(
        given,
        contents,
        || {
            let key = encode_os(path.as_os_str());
            let found = found().lock().ok();
            let own = found.as_ref().and_then(|found| found.get(&key));
            latest(own.map(String::as_str), noted(state.as_ref())).filter(|name| usable(name))
        },
        || one_of(path, &COLLECTED),
    )
}

/// What a folder has been given comes first, then what is in it. Only if that says nothing does it
/// keep the type it had before, and only without one does the library it belongs to count. A
/// synced folder has neither of these.
fn decide(
    given: impl FnOnce() -> Option<String>,
    contents: Contents,
    before: impl FnOnce() -> Option<String>,
    library: impl FnOnce() -> Option<String>,
) -> String {
    const PLAIN: &str = "Generic";
    if let Some(given) = given() {
        return given;
    }
    if contents.synced {
        return format!("{SYNCED}{}", contents.kind.unwrap_or(PLAIN));
    }
    let kind = contents.kind.map(str::to_owned);
    kind.or_else(before)
        .or_else(library)
        .unwrap_or_else(|| PLAIN.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_in_a_folder_counts_more_than_what_it_was() {
        let ty =
            |given: Option<&str>, kind, synced, before: Option<&str>, library: Option<&str>| {
                let own = |name: Option<&str>| name.map(str::to_owned);
                decide(
                    || own(given),
                    Contents { kind, synced },
                    || own(before),
                    || own(library),
                )
            };
        let music = Some("Music");
        assert_eq!(ty(None, None, false, None, None), "Generic");
        assert_eq!(ty(None, music, false, Some("Generic"), None), "Music");
        assert_eq!(ty(None, music, false, Some("Pictures"), None), "Music");
        assert_eq!(ty(None, None, false, music, None), "Music");
        assert_eq!(ty(None, None, false, Some("Generic"), music), "Generic");
        assert_eq!(ty(None, None, false, None, music), "Music");
        assert_eq!(ty(Some("Generic"), music, false, music, music), "Generic");
        assert_eq!(ty(None, music, true, None, None), "StorageProviderMusic");
        assert_eq!(ty(None, None, true, music, music), "StorageProviderGeneric");
    }

    #[test]
    fn the_last_program_to_open_a_folder_knows_its_type() {
        let ty = |found, noted: Option<&str>| latest(found, noted.map(str::to_owned));
        assert_eq!(ty(None, None), None);
        assert_eq!(ty(None, Some("Music")).as_deref(), Some("Music"));
        assert_eq!(ty(Some("Music|"), None).as_deref(), Some("Music"));
        let since = Some("Music|Generic");
        assert_eq!(ty(since, Some("Generic")).as_deref(), Some("Music"));
        assert_eq!(ty(since, Some("Pictures")).as_deref(), Some("Pictures"));
        assert_eq!(ty(since, None), None);
        assert_eq!(ty(Some("nonsense"), None), None);
    }

    #[test]
    fn a_folder_can_name_its_type_in_its_desktop_ini() {
        let folder = std::env::temp_dir().join(format!("rsexplorer-types-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(written(&folder), None);
        let file = folder.join("desktop.ini");
        std::fs::write(&file, "[.ShellClassInfo]\r\nFolderType=Videos\r\n").unwrap();
        assert_eq!(written(&folder), None);
        std::fs::write(&file, "[ViewState]\r\nMode=\r\nFolderType=Music\r\n").unwrap();
        assert_eq!(written(&folder).as_deref(), Some("Music"));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn downloads_has_a_type_of_its_own() {
        let downloads = known_folder(&FOLDERID_Downloads).unwrap();
        assert_eq!(one_of(&downloads, &TYPED).as_deref(), Some("Downloads"));
        assert_eq!(one_of(&downloads, &COLLECTED), None);
        assert_eq!(one_of(&downloads.join("x"), &TYPED), None);
    }
}
