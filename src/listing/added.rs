//! The places in Explorer's navigation pane besides Quick access and the drives. Windows and programs put
//! them there, users take them out, and the Shell says of each whether it is in.
use super::{
    GALLERY_PLACE, HOME_PLACE, Location, Section, namespace_name, namespace_path,
    sources::LIBRARIES,
};
use crate::shell::{
    folder::{DesktopItem, desktop_items},
    properties::key,
};
use std::{
    path::{Path, PathBuf},
    sync::{LazyLock, atomic::AtomicBool},
};
use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        UI::Shell::{SHCONTF_FOLDERS, SHCONTF_NAVIGATION_ENUM},
    },
    core::w,
};
use winreg::HKCR;

/// Whether Windows knows a place at all, in the pane or not.
pub(super) fn known(id: &str) -> bool {
    HKCR.open_subkey(format!(r"CLSID\{id}")).is_ok()
}

/// All of them, in the order of the pane. None if the Shell does not answer. Belongs on a worker.
pub(super) fn places() -> Option<Vec<Location>> {
    static PINNED: LazyLock<Option<PROPERTYKEY>> =
        LazyLock::new(|| key(w!("System.IsPinnedToNameSpaceTree")));
    let flags = SHCONTF_FOLDERS.0 | SHCONTF_NAVIGATION_ENUM.0;
    let items = desktop_items(flags, &AtomicBool::new(false), |child| {
        child
            .item()
            .zip(PINNED.as_ref())
            .and_then(|(item, pinned)| unsafe { item.GetBool(pinned) }.ok())
            .is_some_and(|pinned| pinned.as_bool())
    })
    .ok()?;
    Some(items.into_iter().filter_map(place).collect())
}

/// A place RSExplorer can show: one it has a page for, or a folder, as those of sync providers are.
/// What a removed program has left behind goes by its identifier or has no folder any more.
fn place(DesktopItem { name, path, .. }: DesktopItem) -> Option<Location> {
    let location = |label: String, path: PathBuf, section| {
        Some(Location {
            label,
            path,
            section,
        })
    };
    if name.starts_with("::") {
        return None;
    }
    if path.as_os_str().eq_ignore_ascii_case(LIBRARIES) {
        return location(name, LIBRARIES.into(), Section::Tree);
    }
    if let Some(own) = path.to_str().and_then(namespace_path) {
        let label = namespace_name(Path::new(own)).map_or(name, str::to_owned);
        let section = if [HOME_PLACE, GALLERY_PLACE].contains(&own) {
            Section::Lead
        } else {
            Section::Tree
        };
        return location(label, own.into(), section);
    }
    (path.is_absolute() && path.is_dir() && !crate::shell::capture::made_up())
        .then(|| location(name, path, Section::Tree))
        .flatten()
}
