//! A program (or a shortcut to it) can share an image-list index with
//! another item and still need a different elevation overlay. Ask the
//! item's own icon extractor about both before interning the pixels.
use super::{
    HICON, IWICImagingFactory, IconKey, OwnedIcon, RgbaImage, icon_pixels, imageops, load_place,
    resource_pixels, system_icon_index, system_list_icon,
};
use crate::shell::{content, items};
use std::path::Path;
use windows::{
    Win32::UI::{
        Shell::{
            GIL_CHECKSHIELD, GIL_FORCENOSHIELD, GIL_FORSHELL, GIL_SHIELD, IExtractIconW,
            IShellFolder, SHBindToParent, SHGSI_ICONLOCATION, SHGetStockIconInfo, SHSTOCKICONINFO,
            SIID_SHIELD,
        },
        WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON},
    },
    core::{Interface, PCWSTR},
};

pub(super) fn local_file(path: &Path) -> Option<std::fs::Metadata> {
    if !content::fixed_drive(path) {
        return None;
    }
    let meta = std::fs::symlink_metadata(path).ok()?;
    (meta.is_file() && content::readable(&meta)).then_some(meta)
}

pub(super) fn small_file(key: &IconKey) -> Option<&Path> {
    if key.thumb.is_some()
        || !key.size.frame()
        || key.folder
        || !(application(key) || key.extension.eq_ignore_ascii_case("ico"))
    {
        return None;
    }
    key.place.as_deref().map(Path::new)
}

pub(super) fn application(key: &IconKey) -> bool {
    !key.folder && matches!(key.extension.to_str(), Some("lnk" | "exe"))
}

fn extractor(path: &Path) -> Option<IExtractIconW> {
    let id = items::parse(path).ok()?;
    let mut child = std::ptr::null_mut();
    let folder: IShellFolder = unsafe { SHBindToParent(id.0, Some(&mut child)) }.ok()?;
    if child.is_null() {
        return None;
    }
    unsafe { folder.GetUIObjectOf(Default::default(), &[child], None) }.ok()
}

fn shield(edge: u32, factory: &IWICImagingFactory) -> Option<RgbaImage> {
    let mut info = SHSTOCKICONINFO {
        cbSize: size_of::<SHSTOCKICONINFO>() as u32,
        ..Default::default()
    };
    unsafe { SHGetStockIconInfo(SIID_SHIELD, SHGSI_ICONLOCATION, &mut info) }.ok()?;
    let file = info.szPath;
    let end = file.iter().position(|&ch| ch == 0)?;
    // Keep the frame's transparent margins. Only the 16px source fills its box.
    let size = edge.div_ceil(2);
    resource_pixels(file[..end].to_vec(), info.iIcon, size, factory)
}

/// A failure to extract (including S_FALSE) falls back to the system
/// list. The location can be an opaque token. Only hand it back to the
/// same Shell object, never open or execute the target.
pub(super) fn frame(key: &IconKey, path: &Path, factory: &IWICImagingFactory) -> Option<RgbaImage> {
    let small = key.thumb.is_none() && key.size.frame();
    // The list has the drawing made for this size. What a link's own extractor gives for a
    // document is a larger one, scaled down.
    let listed = small
        && key.extension == "lnk"
        && key.size.pixels() == unsafe { GetSystemMetrics(SM_CXSMICON) }.max(1) as u32;
    let mut elevate = false;
    let mut extracted = None;
    if application(key)
        && let Some(handler) = extractor(path)
    {
        let mut name = [0u16; 520];
        let mut index = 0;
        let mut flags = 0;
        if unsafe {
            handler.GetIconLocation(
                GIL_FORSHELL | GIL_CHECKSHIELD,
                &mut name,
                &mut index,
                &mut flags,
            )
        }
        .is_ok()
        {
            elevate = flags & (GIL_SHIELD | GIL_FORCENOSHIELD) == GIL_SHIELD;
            if small && !listed && name[0] != 0 && name.contains(&0) {
                let mut raw = HICON::default();
                let result = unsafe {
                    handler.Extract(
                        PCWSTR(name.as_ptr()),
                        index as u32,
                        Some(&mut raw),
                        None,
                        key.size.pixels(),
                    )
                };
                if !raw.is_invalid() {
                    let icon = OwnedIcon(raw);
                    if result.is_ok()
                        && let Ok(bitmap) = unsafe { factory.CreateBitmapFromHICON(icon.0) }
                        && let Ok(source) = bitmap.cast()
                    {
                        extracted = icon_pixels(factory, &source, key.size);
                    }
                }
            }
        }
    }
    let mut image = extracted.or_else(|| {
        if small {
            system_list_icon(system_icon_index(key)?, key.size, factory)
        } else {
            load_place(path.as_os_str(), key.size, factory)
        }
    })?;
    if elevate && let Some(badge) = shield(image.width().min(image.height()), factory) {
        let x = image.width().saturating_sub(badge.width());
        let y = image.height().saturating_sub(badge.height());
        imageops::overlay(&mut image, &badge, i64::from(x), i64::from(y));
    }
    Some(image)
}
