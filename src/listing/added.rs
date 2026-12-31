//! What programs add to the navigation pane: synced folders, and Linux. Each is registered on the
//! desktop and pinned to the pane. A program that was removed can leave its folder or a part of its
//! registration behind, and neither puts anything in Explorer's pane.
use super::{Location, Section, known_folder, shell_name};
use crate::shell::registered_text;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
use windows::core::GUID;
use winreg::{HKCR, HKCU, HKLM, RegKey};

const DESKTOP: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Desktop\NameSpace";
const LINUX: &str = "{B2B4A4D1-2754-4140-A2EB-9A76D9D7CDC6}";

/// Everything that is registered on the desktop, for all users and for this one.
fn registered() -> BTreeSet<String> {
    [HKLM, HKCU]
        .iter()
        .filter_map(|root| root.open_subkey(DESKTOP).ok())
        .flat_map(|key| key.enum_keys().flatten().collect::<Vec<_>>())
        .map(|id| id.to_ascii_uppercase())
        .collect()
}

/// The registration of a place, if it is pinned to the pane. Users can unpin one there as well.
fn pinned(id: &str) -> Option<RegKey> {
    let key = HKCR.open_subkey(format!(r"CLSID\{id}")).ok()?;
    let pin = key.get_value::<u32, _>("System.IsPinnedToNameSpaceTree");
    pin.is_ok_and(|pin| pin != 0).then_some(key)
}

/// What Windows calls a place. One that has lost its name goes by its identifier.
fn name(id: &str) -> Option<String> {
    shell_name(Path::new(&format!("shell:::{id}"))).filter(|name| !name.starts_with("::"))
}

pub(super) fn linux() -> bool {
    registered().contains(LINUX) && pinned(LINUX).is_some() && name(LINUX).is_some()
}

/// The folder a place stands for. Only those of sync providers stand for one.
fn folder(key: &RegKey) -> Option<PathBuf> {
    let target = key.open_subkey(r"Instance\InitPropertyBag").ok()?;
    registered_text(&target, "TargetFolderPath")
        .map(PathBuf::from)
        .or_else(|| {
            let id = registered_text(&target, "TargetKnownFolder")?;
            known_folder(&GUID::try_from(id.trim_matches(['{', '}'])).ok()?)
        })
        .filter(|path| path.is_absolute() && path.is_dir())
}

/// The synced folders, in the order of the pane.
pub(super) fn synced() -> Vec<Location> {
    if crate::shell::capture::made_up() {
        return Vec::new();
    }
    let mut found: Vec<(u32, Location)> = registered()
        .iter()
        .filter_map(|id| {
            let key = pinned(id)?;
            let path = folder(&key)?;
            let order = key.get_value("SortOrderIndex").unwrap_or(u32::MAX);
            let place = Location {
                label: name(id)?,
                path,
                section: Section::Tree,
            };
            Some((order, place))
        })
        .collect();
    found.sort_by(|(a, left), (b, right)| (a, &left.label).cmp(&(b, &right.label)));
    found.into_iter().map(|(_, place)| place).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_registered_or_has_no_name_is_left_out() {
        const NOTHING: &str = "{018D5C66-0000-0000-0000-224DE2ED1FE6}";
        assert!(!registered().contains(NOTHING));
        assert!(pinned(NOTHING).is_none());
        assert_eq!(name(NOTHING), None);
        for place in synced() {
            assert!(place.path.is_dir(), "{place:?}");
            assert!(!place.label.starts_with("::"), "{place:?}");
        }
    }

    #[test]
    fn only_a_folder_that_is_there_stands_for_a_place() {
        // The Recycle Bin is on the desktop and stands for no folder.
        let bin = HKCR.open_subkey(r"CLSID\{645FF040-5081-101B-9F08-00AA002F954E}");
        assert_eq!(folder(&bin.unwrap()), None);
    }
}
