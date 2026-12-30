//! What Windows calls folders that go by another name than their directory's: the user's own
//! folder, Public Documents, and Users or Program Files in most languages.
use super::{known_folder, paths::same_path, shell_name};
use std::{
    collections::HashMap,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{OnceLock, RwLock},
};
use windows::Win32::{
    Storage::FileSystem::{FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SYSTEM},
    UI::Shell::FOLDERID_Profile,
};

/// The names found so far. A folder with only its directory's name has none.
static FOUND: RwLock<Option<HashMap<PathBuf, Option<String>>>> = RwLock::new(None);

/// The user's own folder and the name it has as a place on the desktop. Below its drive it goes
/// by its directory's name.
pub(crate) fn profile() -> Option<&'static (PathBuf, String)> {
    static PROFILE: OnceLock<Option<(PathBuf, String)>> = OnceLock::new();
    PROFILE
        .get_or_init(|| {
            let path = known_folder(&FOLDERID_Profile)?;
            let name = shell_name(&path)
                .or_else(|| Some(path.file_name()?.to_string_lossy().into_owned()))?;
            Some((path, name))
        })
        .as_ref()
}

/// The name of a folder, if it differs from its directory's and has been looked up.
pub(crate) fn of(path: &Path) -> Option<String> {
    FOUND.read().ok()?.as_ref()?.get(path)?.clone()
}

/// Looks up a folder and those it is in, before the folder is shown. This asks the Shell, so it
/// belongs on a worker. Windows only reads other names for folders that are marked for it.
pub(crate) fn look_up(path: &Path) {
    for folder in path.ancestors().filter(|folder| folder.parent().is_some()) {
        let known = |found: &Option<HashMap<_, _>>| {
            found
                .as_ref()
                .is_some_and(|found| found.contains_key(folder))
        };
        if own(folder) || FOUND.read().is_ok_and(|found| known(&found)) {
            continue;
        }
        let flags = std::fs::symlink_metadata(folder).map_or(0, |found| found.file_attributes());
        remember(folder, ask(folder, flags));
    }
}

/// The name of a folder with these attributes in the list of the folder it is in, if it differs
/// from its directory's. This can ask the Shell, so it belongs on the worker that reads the list.
/// It asks again each time the folder is read anew, as the name can have changed.
pub(crate) fn listed(folder: &Path, flags: u32) -> Option<String> {
    if !marked(flags) || own(folder) {
        return None;
    }
    let name = ask(folder, flags);
    remember(folder, name.clone());
    name
}

fn own(folder: &Path) -> bool {
    profile().is_some_and(|(own, _)| same_path(own, folder))
}

fn marked(flags: u32) -> bool {
    flags & (FILE_ATTRIBUTE_READONLY.0 | FILE_ATTRIBUTE_SYSTEM.0) != 0
}

fn ask(folder: &Path, flags: u32) -> Option<String> {
    (marked(flags) && folder.join("desktop.ini").exists())
        .then(|| shell_name(folder))
        .flatten()
        .filter(|name| folder.file_name().is_none_or(|own| own != name.as_str()))
}

fn remember(folder: &Path, name: Option<String>) {
    if let Ok(mut found) = FOUND.write() {
        found
            .get_or_insert_default()
            .insert(folder.to_owned(), name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_names_the_users_folder_and_the_public_ones() {
        use windows::Win32::UI::Shell::FOLDERID_PublicDocuments;
        let (path, name) = profile().unwrap();
        assert!(path.is_absolute() && !name.is_empty());
        look_up(path);
        assert_eq!(of(path), None);
        let documents = known_folder(&FOLDERID_PublicDocuments).unwrap();
        look_up(&documents);
        let shown = shell_name(&documents);
        let own = documents.file_name().unwrap().to_str();
        assert_eq!(of(&documents), shown.filter(|name| own != Some(name)));
        assert_eq!(of(Path::new(r"C:\no such folder")), None);
        // A list has the same name for it, and the directory's for a folder without another.
        let flags = std::fs::symlink_metadata(&documents)
            .unwrap()
            .file_attributes();
        assert_eq!(listed(&documents, flags), of(&documents));
        assert_eq!(listed(&documents, flags & !3 & !4), None);
        assert_eq!(listed(path, FILE_ATTRIBUTE_READONLY.0), None);
    }
}
