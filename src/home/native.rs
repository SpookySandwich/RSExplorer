//! Collect ordinary Home rows on the enumeration STA. Only owned data
//! crosses to the UI thread.
use crate::locale::{Text, tr};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use super::{HomeContents, HomeItem};
use crate::{
    listing,
    page::shell::{Child, walk},
    shell::home::{self, HOME},
    shell_icons::{FirstIcons, IconKey, IconSize, ShellIcons, initial_scale},
};

impl crate::page::source::Data for HomeContents {
    // A few dozen short records, never bitmaps. Repeated Home tabs open
    // immediately without launching the same Shell enumeration for every +.
    const KEEP_WHILE_CLOSED: bool = true;
    const REVALIDATE_AFTER: Duration = Duration::from_secs(5);
    type Input = Arc<home::QuickAccess>;
    fn input(cx: &gpui::App) -> Self::Input {
        crate::app::Catalog::quick_access(cx, Self::REVALIDATE_AFTER)
    }

    fn known_icons(quick: &Self::Input, cx: &mut gpui::App) -> Option<(IconSize, FirstIcons)> {
        #[cfg(feature = "comparison")]
        if std::env::var_os("RSEXPLORER_COMPARE_COLLECTION").is_some() {
            return None;
        }
        // contents() reads this same immutable set of pins. Their provider
        // names and the rest of Home can be looked up while artwork loads.
        let pins = quick.ready()?;
        let size = IconSize::new(super::TILE_ICON, initial_scale());
        let keys = pins
            .iter()
            .map(|pin| IconKey::pin(&pin.path, &pin.label, size));
        Some((size, ShellIcons::prepare_pins(keys, size, cx)))
    }

    fn first_icons(&self, size: Option<IconSize>, cx: &mut gpui::App) -> FirstIcons {
        let size = size.unwrap_or_else(|| IconSize::new(super::TILE_ICON, initial_scale()));
        ShellIcons::prepare_pins(
            self.pins
                .iter()
                .map(|pin| IconKey::pin(&pin.place, &pin.name, size)),
            size,
            cx,
        )
    }

    fn read(
        quick: Self::Input,
        cancel: &AtomicBool,
        preview: Option<futures_channel::oneshot::Sender<Self>>,
    ) -> Result<Self, String> {
        #[cfg(feature = "comparison")]
        if let Some((root, rows)) = crate::page::source::fixture(cancel)? {
            let (mut pins, files): (Vec<_>, Vec<_>) = rows
                .into_iter()
                .map(|e| HomeItem {
                    name: e.name().to_string().into(),
                    place: e.path.clone(),
                    detail: if e.is_dir {
                        tr(Text::StoredLocally).into()
                    } else {
                        root.display().to_string().into()
                    },
                    account: Default::default(),
                    activity: Default::default(),
                    accessed: e.modified,
                    access_label: Default::default(),
                    modified: e.modified,
                    bytes: e.size,
                    kind: e.kind.to_string().into(),
                    pinned: e.is_dir,
                    shared: false,
                    status: None,
                })
                .partition(|item| item.pinned);
            if crate::shell::capture::made_up() {
                pins.extend(quick.read().iter().map(|pin| HomeItem {
                    name: pin.label.clone().into(),
                    detail: tr(Text::StoredLocally).into(),
                    place: pin.path.clone(),
                    kind: tr(Text::FileFolder).into(),
                    pinned: true,
                    ..HomeItem::default()
                }));
            }
            let pins = publish_pins(pins, preview);
            return Ok(Self {
                pins,
                files: files.into(),
            });
        }
        contents(&quick, cancel, preview)
    }
}

fn contents(
    quick: &home::QuickAccess,
    cancel: &AtomicBool,
    preview: Option<futures_channel::oneshot::Sender<HomeContents>>,
) -> Result<HomeContents, String> {
    let trails = &home::Trails::default();
    std::thread::scope(|scope| {
        // Windows takes as long for the documents as for the folders, and neither needs the other.
        let reading = std::thread::Builder::new()
            .name("rsexplorer-documents".into())
            .spawn_scoped(scope, || documents(trails, cancel));
        let pins = folders(quick, trails, cancel, preview)?;
        let mut files = match reading {
            Ok(reading) => reading.join().map_err(|_| String::new())?,
            Err(_) => documents(trails, cancel),
        }?;
        files.retain(|file| !pins.iter().any(|pin| pin.place == file.place));
        Ok(HomeContents {
            pins,
            files: files.into(),
        })
    })
}

fn folders(
    quick: &home::QuickAccess,
    trails: &home::Trails,
    cancel: &AtomicBool,
    preview: Option<futures_channel::oneshot::Sender<HomeContents>>,
) -> Result<Arc<[HomeItem]>, String> {
    let _apartment = crate::shell::Apartment::ole()?;
    // Home can omit the Quick access group from mixed enumeration, or files from
    // non-folder-only enumeration. Use the same rows as the navigation tree.
    let rows = quick.read();
    if cancel.load(Ordering::Relaxed) {
        return Ok(Arc::default());
    }
    let places = crate::shell::several(rows, |pin| folder_location(&pin.path, trails));
    let mut pins: Vec<_> = rows
        .iter()
        .zip(places)
        .map(|(pin, (location, status))| HomeItem {
            name: pin.label.clone().into(),
            detail: location.into(),
            place: pin.path.clone(),
            kind: tr(Text::FileFolder).into(),
            pinned: pin.pinned,
            status,
            ..HomeItem::default()
        })
        .collect();
    // The ones that are only used often follow those that are pinned, by name.
    pins.sort_by_key(|pin| !pin.pinned);
    let pinned = pins.partition_point(|pin| pin.pinned);
    pins[pinned..].sort_by_cached_key(|pin| listing::NaturalName::new(&pin.name));
    Ok(publish_pins(pins, preview))
}

fn documents(trails: &home::Trails, cancel: &AtomicBool) -> Result<Vec<HomeItem>, String> {
    let _apartment = crate::shell::Apartment::ole()?;
    let mut synced = HashMap::new();
    let mut files = Vec::new();
    walk(HOME, tr(Text::Home), |child| {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        files.extend(file(child, &mut synced));
        true
    })?;
    // Many documents are in the same few folders.
    let folder = |file: &HomeItem| {
        let place = Some(&file.place).filter(|place| place.is_absolute())?;
        Some(place.parent().unwrap_or(place).to_owned())
    };
    let mut folders: Vec<_> = files.iter().filter_map(folder).collect();
    folders.sort_unstable();
    folders.dedup();
    let names = crate::shell::several(&folders, |folder| match names_to(folder, trails) {
        Some(names) => names.join("\\"),
        None => with_provider(folder, &provider(folder)),
    });
    for file in &mut files {
        if let Some(folder) = folder(file)
            && let Ok(index) = folders.binary_search(&folder)
        {
            file.detail = names[index].clone().into();
        }
    }
    Ok(files)
}
/// The items Home shows, for a search from there. Home remembers folders and files that are no
/// longer on the disk, and Explorer finds those as well.
pub(crate) fn entries() -> Vec<listing::Entry> {
    let quick = home::QuickAccess::default();
    let Ok(contents) = contents(&quick, &AtomicBool::new(false), None) else {
        return Vec::new();
    };
    let folders = contents.pins.iter().map(|item| (item, true));
    let files = contents.files.iter().map(|item| (item, false));
    folders
        .chain(files)
        .filter(|(item, _)| item.place.is_absolute())
        .map(|(item, folder)| {
            let known = std::fs::metadata(&item.place).ok();
            let modified = known
                .and_then(|meta| meta.modified().ok())
                .or(item.modified);
            listing::Record::file(item.place.clone(), folder, item.bytes, modified, false)
        })
        .collect()
}
fn publish_pins(
    pins: Vec<HomeItem>,
    preview: Option<futures_channel::oneshot::Sender<HomeContents>>,
) -> Arc<[HomeItem]> {
    let pins: Arc<[HomeItem]> = pins.into();
    if let Some(preview) = preview {
        let _ = preview.send(HomeContents {
            pins: pins.clone(),
            files: Arc::from([]),
        });
    }
    pins
}

/// A document, without the folder it is in if it is on this PC.
fn file(child: &Child<'_>, synced: &mut HashMap<PathBuf, bool>) -> Option<HomeItem> {
    let (folder, shared) = child.folder_and_shared()?;
    if folder {
        return None;
    }
    let place = home::identity(child)?;
    let name = child.name()?;
    let local = place.is_absolute();
    // One that is only online has a state of its own.
    let has_state = match place.parent().filter(|_| local) {
        Some(folder) => *synced
            .entry(folder.to_owned())
            .or_insert_with(|| crate::shell::content::synced(folder)),
        None => !local,
    };
    let info = home::File::read(child, local, has_state);
    let detail = if local {
        String::new()
    } else if place.as_os_str().as_encoded_bytes().starts_with(b"::") {
        tr(Text::StoredLocally).to_owned()
    } else {
        info.location
            .or_else(|| home::website(&place).map(str::to_owned))
            .unwrap_or_default()
    };
    let shown = if local { &place } else { Path::new(&name) };
    let kind = listing::types::of(shown, false).name.into();
    Some(HomeItem {
        place,
        name: name.into(),
        detail: detail.into(),
        account: info.account.unwrap_or_default().into(),
        activity: info.activity.unwrap_or_default().into(),
        accessed: info.accessed,
        access_label: Default::default(),
        modified: info.modified,
        bytes: info.bytes,
        pinned: info.pinned,
        kind,
        shared,
        status: info.status,
    })
}

/// A server that does not answer would hold everything up.
fn names_to(path: &Path, trails: &home::Trails) -> Option<Vec<String>> {
    crate::shell::content::local_drive(path)
        .then(|| trails.down_to(path))
        .flatten()
}

/// Where a folder is, and what its sync provider says of it. One with nothing above it but the
/// desktop, as Downloads is, has no place to name.
fn folder_location(path: &Path, trails: &home::Trails) -> (String, Option<u32>) {
    let (names, status) = if crate::shell::content::local_drive(path) {
        trails.with_state(path)
    } else {
        (None, None)
    };
    let Some(mut names) = names else {
        return (provider(path), status);
    };
    names.pop();
    let location = if names.is_empty() {
        tr(Text::StoredLocally).to_owned()
    } else {
        names.join("\\")
    };
    (location, status)
}
/// Registry-backed sync labels can be shorter than the folder's name. Ask once
/// per root on the worker so both the navigation pane and Home use the Shell label.
fn provider_root(path: &Path) -> Option<&Path> {
    path.ancestors().find(|root| {
        root.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name == "OneDrive" || name.starts_with("OneDrive - "))
    })
}

fn provider(path: &Path) -> String {
    let Some(root) = provider_root(path) else {
        return tr(Text::StoredLocally).to_owned();
    };
    listing::shell_name(root).unwrap_or_else(|| {
        root.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    })
}
fn with_provider(path: &Path, provider: &str) -> String {
    let text = path.to_string_lossy();
    let Some(root) = provider_root(path) else {
        return text.into_owned();
    };
    let rest = text
        .strip_prefix(&*root.to_string_lossy())
        .unwrap_or_default();
    format!("{provider}{rest}")
}
