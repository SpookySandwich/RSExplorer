//! Read the same Shell collection as Explorer. Never decode an image, open its data
//! stream or ask the sync provider to download a file while building the index.

use crate::locale::{Text, tr};
use std::{
    collections::HashMap,
    ffi::OsString,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};

use futures_channel::oneshot;
use windows::{
    Win32::{
        Foundation::HWND,
        Storage::FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, GetFileAttributesExW, GetFileExInfoStandard,
            WIN32_FILE_ATTRIBUTE_DATA,
        },
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::Shell::{
            FOLDERID_PicturesLibrary, IShellItem, IShellLibrary, KF_FLAG_DEFAULT, LMD_DEFAULT,
            SHGetKnownFolderItem, SHShowManageLibraryUI, ShellLibrary,
        },
    },
    core::{HSTRING, PCWSTR},
};

use super::{Picture, catalog::Snapshot, photos::Media};
use crate::{
    page::{index, shell::walk},
    shell::Apartment,
};

const GALLERY: &str = "shell:::{e88865ea-0e1c-4e20-9aa6-edcd0212c87c}";
// The index can supply several hundred metadata rows in a few dozen milliseconds.
// Sort enough of them to account for older images imported recently. The slower
// namespace fallback is already in Gallery order and can paint a smaller batch.
const INDEX_PREVIEW: usize = 512;
const NAMESPACE_PREVIEW: usize = 80;

pub(super) fn pictures(
    cancel: &AtomicBool,
    mut preview: Option<oneshot::Sender<Snapshot>>,
) -> Result<Snapshot, String> {
    let _apartment = Apartment::ole()?;
    let roots = sources().unwrap_or_default();
    let mut pictures = Vec::new();
    let mut known_types = HashMap::<OsString, Arc<str>>::new();
    let mut add = |pictures: &mut Vec<Picture>,
                   place: PathBuf,
                   modified: Option<SystemTime>,
                   dated: Option<SystemTime>,
                   size,
                   media: Media,
                   preview_count| {
        // Resolve associations on the worker once per extension. The tooltip
        // and details pane share the resulting string without a Shell lookup.
        let extension = place.extension().unwrap_or_default();
        let kind = known_types.get(extension).cloned().unwrap_or_else(|| {
            let kind = crate::listing::types::of(&place, false).name;
            known_types.insert(extension.to_owned(), kind.clone());
            kind
        });
        pictures.push(Picture {
            place,
            modified,
            dated,
            kind,
            size,
            media,
        });
        if pictures.len() == preview_count
            && let Some(preview) = preview.take()
        {
            let _ = preview.send(Snapshot::new(pictures.clone(), roots.clone()));
        }
    };
    // In the Search provider, no scope means every indexed file. A missing library
    // must never broaden Gallery to unrelated drives or user documents.
    if !roots.is_empty() {
        let query = index::Query {
            roots: &roots,
            media: true,
            ..Default::default()
        };
        let result = index::query(query, cancel, |row| {
            if row.attributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0 {
                let media = Media::new(row.dimensions, row.frame, row.duration);
                add(
                    &mut pictures,
                    row.path,
                    row.modified,
                    row.dated,
                    row.size,
                    media,
                    INDEX_PREVIEW,
                );
            }
            true
        });
        if cancel.load(Ordering::Relaxed) {
            return Ok(Snapshot::default());
        }
        if result.is_ok() && !pictures.is_empty() {
            return Ok(Snapshot::new(pictures, roots));
        }
        pictures.clear();
    }
    // Search may be disabled or a library source may not be indexed. Ask the
    // actual Gallery folder for its children, never recursively crawl the disk.
    walk(GALLERY, tr(Text::Gallery), |child| {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        if let Some(place) = child.path().filter(|p| p.is_absolute())
            && let Some((date, size)) = attributes(&place)
        {
            let media = Media::new(None, None, None);
            add(
                &mut pictures,
                place,
                date,
                None,
                size,
                media,
                NAMESPACE_PREVIEW,
            );
        }
        true
    })?;
    if cancel.load(Ordering::Relaxed) {
        return Ok(Snapshot::default());
    }
    Ok(Snapshot::new(pictures, roots))
}

/// Do not open a property handler for every photo. A path-attribute request returns
/// the timestamps, size and directory flag without reading the file's contents.
fn attributes(path: &Path) -> Option<(Option<SystemTime>, Option<u64>)> {
    let mut data = WIN32_FILE_ATTRIBUTE_DATA::default();
    let path = path
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    let found = unsafe {
        GetFileAttributesExW(
            PCWSTR(path.as_ptr()),
            GetFileExInfoStandard,
            std::ptr::from_mut(&mut data).cast(),
        )
    }
    .is_ok();
    if !found {
        return Some((None, None));
    }
    if data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
        return None;
    }
    let size = (u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow);
    Some((index::time(data.ftLastWriteTime), Some(size)))
}

pub(super) fn sources() -> windows::core::Result<Vec<PathBuf>> {
    let library: IShellLibrary =
        unsafe { CoCreateInstance(&ShellLibrary, None, CLSCTX_INPROC_SERVER) }?;
    unsafe { library.LoadLibraryFromKnownFolder(&FOLDERID_PicturesLibrary, 0) }?;
    crate::shell::folder::library_roots(&library)
}

/// Use the Shell's management dialog. Only its explicit user-confirmed actions can
/// add or remove source folders, and a subsequent refresh picks up those changes.
pub(super) fn manage(owner: Option<isize>) -> Result<(), String> {
    let _apartment = Apartment::ole()?;
    let library: IShellItem =
        unsafe { SHGetKnownFolderItem(&FOLDERID_PicturesLibrary, KF_FLAG_DEFAULT, None) }
            .map_err(|error| crate::shell::failed("Could not open the Pictures library", error))?;
    unsafe {
        SHShowManageLibraryUI(
            &library,
            HWND(owner.unwrap_or_default() as *mut _),
            &HSTRING::from(tr(Text::Gallery)),
            PCWSTR::null(),
            LMD_DEFAULT,
        )
    }
    .map_err(|error| crate::shell::failed("Could not manage this collection", error))
}
