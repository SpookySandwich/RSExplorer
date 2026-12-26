//! One Shell cache and parent-folder binding per batch. ISharedBitmap
//! owns its HBITMAP until WIC has copied the pixels. The Shell handles
//! external thumbnail handlers out of process.
mod png;

use super::{Artwork, IWICImagingFactory, RgbaImage, adornment, pixels, shortcut};
use crate::shell::{content, items};
use std::{cell::OnceCell, ffi::OsStr, os::windows::fs::MetadataExt, path::Path};
use windows::{
    Win32::{
        Graphics::{
            Gdi::HPALETTE,
            Imaging::{WICBitmapIgnoreAlpha, WICBitmapUseAlpha},
        },
        Storage::CloudFilters::{
            CF_SYNC_ROOT_BASIC_INFO, CF_SYNC_ROOT_INFO_BASIC, CfGetSyncRootInfoByPath,
        },
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::Shell::{
            IThumbnailCache, LocalThumbnailCache, WTS_E_EXTRACTIONPENDING, WTS_EXTRACTDONOTCACHE,
            WTS_FORCEEXTRACTION, WTS_INCACHEONLY, WTS_REQUIRESURROGATE, WTS_SCALETOREQUESTEDSIZE,
            WTS_SKIPFASTEXTRACT, WTSAT_ARGB,
        },
    },
    core::{HSTRING, Interface},
};

// Windows can hide the reparse tag from directory queries by ordinary apps.
// Use Cloud Files' sync-root query and the file's recall attributes instead.
fn cloud_placeholder(path: &Path, attributes: u32) -> bool {
    if !content::placeholder(attributes) || !content::fixed_drive(path) {
        return false;
    }
    let mut info = CF_SYNC_ROOT_BASIC_INFO::default();
    unsafe {
        CfGetSyncRootInfoByPath(
            &HSTRING::from(path.as_os_str()),
            CF_SYNC_ROOT_INFO_BASIC,
            (&mut info as *mut CF_SYNC_ROOT_BASIC_INFO).cast(),
            size_of::<CF_SYNC_ROOT_BASIC_INFO>() as u32,
            None,
        )
    }
    .is_ok()
}

#[derive(Default)]
pub(super) struct Batch {
    cache: OnceCell<Option<IThumbnailCache>>,
    items: items::Siblings,
    frames: adornment::Frames,
    pub(super) pending: bool,
    pub(super) local_only: bool,
}

impl Batch {
    pub(super) fn load(
        &mut self,
        name: &OsStr,
        side: u32,
        artwork: Artwork,
        factory: &IWICImagingFactory,
    ) -> Option<RgbaImage> {
        let path = Path::new(name);
        let meta = std::fs::symlink_metadata(path).ok()?;
        let directory = meta.is_dir() || shortcut::local_folder(path);
        let suffix = path.extension().unwrap_or_default().to_ascii_lowercase();
        let video = !directory && content::video_type(&suffix);
        // Use the cache first for placeholders and never open their file data.
        // On a miss, only Cloud Files photo placeholders reach the provider.
        let cached_only = !content::local_drive(path)
            || !content::readable(&meta)
            || !(directory
                || content::picture_type(&suffix)
                || video && content::preview_allowed(path)
                || shortcut::local_picture(path));
        if self.local_only && cached_only {
            return None;
        }
        if !cached_only
            && !directory
            && artwork == Artwork::Grid
            && suffix == "png"
            && let Some(source) = png::load(path, &meta, side, factory)
            && let Some(image) = self.frames.render_picture(&source, side, artwork, factory)
        {
            return Some(image);
        }
        let cache = self
            .cache
            .get_or_init(|| unsafe {
                CoCreateInstance(&LocalThumbnailCache, None, CLSCTX_INPROC_SERVER).ok()
            })
            .as_ref()?;
        let item = self.items.item(path)?;
        let fetch = |flags| {
            let mut image = None;
            unsafe { cache.GetThumbnail(&item, side, flags, Some(&mut image), None, None) }.ok()?;
            image
        };
        let flags = if cached_only {
            WTS_INCACHEONLY
        } else {
            WTS_REQUIRESURROGATE
        };
        let mut shared = if cached_only && !directory {
            // Explorer can reuse thumbnails cached at a different size.
            // The cache-only lookup must not require the exact framed edge.
            [side, 256, 96, 48]
                .into_iter()
                .find_map(|edge| {
                    let mut image = None;
                    unsafe {
                        cache.GetThumbnail(
                            &item,
                            edge,
                            WTS_INCACHEONLY,
                            Some(&mut image),
                            None,
                            None,
                        )
                    }
                    .ok()?;
                    image
                })
                .or_else(|| {
                    if !content::picture_type(&suffix)
                        || !cloud_placeholder(path, meta.file_attributes())
                    {
                        return None;
                    }
                    let item = crate::shell::shell_item(path).ok()?;
                    let mut image = None;
                    // The Shell routes a dehydrated Cloud Files item to its sync
                    // provider. Skip local EXIF extraction and require a surrogate.
                    match unsafe {
                        cache.GetThumbnail(
                            &item,
                            side,
                            WTS_REQUIRESURROGATE | WTS_SKIPFASTEXTRACT,
                            Some(&mut image),
                            None,
                            None,
                        )
                    } {
                        Ok(()) => image,
                        Err(error) => {
                            self.pending = error.code() == WTS_E_EXTRACTIONPENDING;
                            None
                        }
                    }
                })
        } else if directory || (artwork == Artwork::Fitted && !video) {
            // Keep the natural Shell cache resolution when measuring a new
            // grid. The fitter uses it to derive both image and row height.
            fetch(flags)
        } else {
            fetch(flags | WTS_SCALETOREQUESTEDSIZE)
        }?;
        let mut alpha = unsafe { shared.GetFormat() }.ok()? == WTSAT_ARGB;
        // Folder thumbnails occasionally have flattened black margins.
        // Ask the provider for an ARGB copy without changing the OS cache.
        if directory && !alpha {
            if cached_only {
                return None;
            }
            shared = fetch(WTS_REQUIRESURROGATE | WTS_FORCEEXTRACTION | WTS_EXTRACTDONOTCACHE)?;
            alpha = unsafe { shared.GetFormat() }.ok()? == WTSAT_ARGB;
            if !alpha {
                return None;
            }
        }
        let bitmap = unsafe { shared.GetSharedBitmap() }.ok()?;
        let source = unsafe {
            factory.CreateBitmapFromHBITMAP(
                bitmap,
                HPALETTE(std::ptr::null_mut()),
                if alpha {
                    WICBitmapUseAlpha
                } else {
                    WICBitmapIgnoreAlpha
                },
            )
        }
        .ok()?;
        let source = source.cast().ok()?;
        if directory {
            let image = super::icon_pixels(factory, &source, super::IconSize::physical(side))?;
            return Some(adornment::folder(image, side));
        }
        if artwork == Artwork::Gallery {
            return pixels(factory, &source);
        }
        if video {
            let image = pixels(factory, &source)?;
            Some(self.frames.render(image, side, artwork, true, factory))
        } else {
            self.frames.render_picture(&source, side, artwork, factory)
        }
    }
}
