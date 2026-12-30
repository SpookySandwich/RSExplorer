//! The shortcut badge is a separate image-list overlay. The same arrow can
//! sit on a thumbnail, a directory or a file type icon.
use super::{IWICImagingFactory, OwnedIcon, RgbaImage, alpha_bounds, imageops, pixels};
use crate::shell::{content, shortcut};
use std::path::Path;
use windows::{
    Win32::UI::{
        Controls::{IImageList, ILD_TRANSPARENT},
        Shell::{
            IDO_SHGIOI_LINK, SHGetIconOverlayIndexW, SHGetImageList, SHIL_EXTRALARGE, SHIL_JUMBO,
            SHIL_LARGE, SHIL_SMALL,
        },
    },
    core::{Interface, PCWSTR},
};

pub(super) fn local_picture(path: &Path) -> bool {
    if !shortcut::is_link(path)
        || !content::local_drive(path)
        || !std::fs::symlink_metadata(path).is_ok_and(|m| content::readable(&m))
        || !content::preview_allowed(path)
    {
        return false;
    }
    let Some(target) = shortcut::stored_target(path, true) else {
        return false;
    };
    content::local_drive(&target)
        && target
            .extension()
            .is_some_and(|e| content::picture_type(&e.to_ascii_lowercase()))
        && std::fs::symlink_metadata(&target).is_ok_and(|m| m.is_file() && content::readable(&m))
        && content::preview_allowed(&target)
}

/// A link to a folder on this computer shows that folder with what is in it.
pub(super) fn local_folder(path: &Path) -> bool {
    shortcut::is_link(path)
        && content::local_drive(path)
        && shortcut::stored_target(path, true).is_some_and(|target| {
            content::local_drive(&target)
                && std::fs::symlink_metadata(&target)
                    .is_ok_and(|m| m.is_dir() && content::readable(&m))
        })
}

/// The Shell uses the small and large system overlay sizes through Medium,
/// then increases the badge much more slowly than the picture behind it.
pub(super) fn edge(points: f32, scale: f32) -> u32 {
    let px = if points <= 32. {
        (points * scale * 0.4).max(8.)
    } else if points <= 48. {
        13. * scale
    } else {
        // Interpolate from the 13-point extra-large overlay to the 37-point jumbo overlay.
        (13. + (points - 48.) * (37. - 13.) / (256. - 48.)) * scale
    };
    (px.round() as u32).clamp(1, 100)
}

pub(super) fn badge(wanted: u32, factory: &IWICImagingFactory) -> Option<RgbaImage> {
    let slot = unsafe { SHGetIconOverlayIndexW(PCWSTR::null(), IDO_SHGIOI_LINK as i32) };
    if slot <= 0 {
        return None;
    }
    for source in [SHIL_SMALL, SHIL_LARGE, SHIL_EXTRALARGE, SHIL_JUMBO] {
        let Ok(list): windows::core::Result<IImageList> =
            (unsafe { SHGetImageList(source as i32) })
        else {
            continue;
        };
        let Ok(index) = (unsafe { list.GetOverlayImage(slot) }) else {
            continue;
        };
        let Ok(handle) = (unsafe { list.GetIcon(index, ILD_TRANSPARENT.0) }) else {
            continue;
        };
        let icon = OwnedIcon(handle);
        let bitmap = unsafe { factory.CreateBitmapFromHICON(icon.0) }.ok()?;
        let image = pixels(factory, &bitmap.cast().ok()?)?;
        let Some((left, top, right, bottom)) = alpha_bounds(&image) else {
            continue;
        };
        let (width, height) = (right - left + 1, bottom - top + 1);
        if source != SHIL_JUMBO && width.max(height) < wanted {
            continue;
        }
        let cropped = imageops::crop_imm(&image, left, top, width, height).to_image();
        return Some(if width == wanted && height == wanted {
            cropped
        } else {
            imageops::resize(&cropped, wanted, wanted, imageops::FilterType::Triangle)
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arrow_matches_the_physical_shell_sizes() {
        assert_eq!(
            [16., 32., 48., 96., 128.].map(|pt| edge(pt, 2.)),
            [13, 26, 26, 37, 44]
        );
        assert_eq!(
            [16., 32., 48., 96., 256.].map(|pt| edge(pt, 1.)),
            [8, 13, 13, 19, 37]
        );
    }
}
