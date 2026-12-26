//! System image lists are shared by the process. On another monitor,
//! look for the corresponding hand-drawn frame before scaling that list.
//! Only use the stock directory icon when its Shell index matches. Custom
//! icons, per-file handlers and links stay with the Shell.
use super::{IWICImagingFactory, IconKey, RgbaImage, expanded, resource_pixels};
use crate::shell::content;
use std::{
    ffi::OsString,
    fs,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
};
use windows::{
    Win32::UI::{
        Shell::{
            ASSOCF_NONE, ASSOCSTR_DEFAULTICON, AssocQueryStringW, SHGSI_SYSICONINDEX,
            SHGetStockIconInfo, SHLoadIndirectString, SHSTOCKICONINFO, SIID_FOLDER,
        },
        WindowsAndMessaging::{GetSystemMetrics, SM_CXICON, SM_CXSMICON},
    },
    core::{HSTRING, PWSTR},
};

pub(super) fn at_scale(
    key: &IconKey,
    index: i32,
    factory: &IWICImagingFactory,
) -> Option<RgbaImage> {
    let size = key.size.pixels();
    let native = if key.size.small() {
        SM_CXSMICON
    } else {
        SM_CXICON
    };
    if size == unsafe { GetSystemMetrics(native) }.max(1) as u32 {
        return None;
    }
    if key.folder {
        let mut stock = SHSTOCKICONINFO {
            cbSize: size_of::<SHSTOCKICONINFO>() as u32,
            ..Default::default()
        };
        unsafe { SHGetStockIconInfo(SIID_FOLDER, SHGSI_SYSICONINDEX, &mut stock) }.ok()?;
        if index != stock.iSysImageIndex {
            return None;
        }
        let path = stock.szPath;
        return resource_pixels(terminated(&path)?.to_vec(), stock.iIcon, size, factory);
    }
    if key.place.is_some() || key.extension.is_empty() {
        return None;
    }
    let mut kind = OsString::from(".");
    kind.push(&key.extension);
    let mut data = [0; 1024];
    let mut n = data.len() as u32;
    unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_DEFAULTICON,
            &HSTRING::from(kind.as_os_str()),
            None,
            Some(PWSTR(data.as_mut_ptr())),
            &mut n,
        )
    }
    .ok()
    .ok()?;
    let resource = String::from_utf16(terminated(&data)?).ok()?;
    if let Some(path) = packaged(&resource) {
        return packaged_frame(&path, size);
    }
    let (file, index) = location(&resource)?;
    let file = expanded(file)?;
    let path = PathBuf::from(OsString::from_wide(&file));
    local_file(&path)?;
    resource_pixels(file, index, size, factory)
}

fn packaged(resource: &str) -> Option<String> {
    if !resource.starts_with("@{") || !resource.contains("?ms-resource://") {
        return None;
    }
    let mut path = [0; 1024];
    unsafe { SHLoadIndirectString(&HSTRING::from(resource), &mut path, None) }.ok()?;
    String::from_utf16(terminated(&path)?).ok()
}

/// The sizes packages draw their pictures for, edge to edge. The one Windows finds by the name
/// alone is made for a tile, with room around it.
const DRAWN: [u32; 11] = [16, 20, 24, 30, 32, 36, 40, 44, 48, 64, 256];

/// A package's picture, named in place of an icon.
pub(super) fn picture(resource: &str, size: u32) -> Option<PathBuf> {
    let tile = packaged(resource)?;
    let stem = tile.strip_suffix(".png")?;
    let stem = stem.rsplit_once(".scale-").map_or(stem, |(stem, _)| stem);
    let usable =
        |path: &PathBuf| local_file(path).is_some_and(|file| file.len() <= 4 * 1024 * 1024);
    DRAWN
        .iter()
        .filter(|&&drawn| drawn >= size)
        .flat_map(|drawn| {
            ["_altform-unplated", ""]
                .map(|form| PathBuf::from(format!("{stem}.targetsize-{drawn}{form}.png")))
        })
        .find(usable)
        .or_else(|| Some(PathBuf::from(&tile)).filter(usable))
}

fn terminated(buffer: &[u16]) -> Option<&[u16]> {
    let end = buffer.iter().position(|&unit| unit == 0)?;
    (end > 0).then_some(&buffer[..end])
}

fn location(resource: &str) -> Option<(&str, i32)> {
    let (file, index) = resource
        .rsplit_once(',')
        .and_then(|(path, n)| n.trim().parse().ok().map(|i| (path, i)))
        .unwrap_or((resource, 0));
    let file = file.trim().trim_matches('"');
    (!file.is_empty() && !file.contains("%1") && !file.starts_with('@')).then_some((file, index))
}

fn local_file(path: &Path) -> Option<fs::Metadata> {
    if !content::local_drive(path) {
        return None;
    }
    let meta = fs::symlink_metadata(path).ok()?;
    (meta.is_file() && content::readable(&meta)).then_some(meta)
}

fn target_frame(path: &str, size: u32) -> Option<PathBuf> {
    let (prefix, suffix) = path.rsplit_once(".targetsize-")?;
    suffix.strip_suffix(".png")?.parse::<u32>().ok()?;
    Some(PathBuf::from(format!("{prefix}.targetsize-{size}.png")))
}

fn packaged_frame(resolved: &str, size: u32) -> Option<RgbaImage> {
    let path = target_frame(resolved, size)?;
    if local_file(&path)?.len() > 256 * 1024 {
        return None;
    }
    let mut reader = image::ImageReader::open(path).ok()?;
    reader.set_format(image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(size);
    limits.max_image_height = Some(size);
    limits.max_alloc = Some(1024 * 1024);
    reader.limits(limits);
    let mut frame = reader.decode().ok()?.into_rgba8();
    if frame.dimensions() != (size, size) {
        return None;
    }
    // The atlas uses the same straight BGRA byte order as our WIC path.
    for pixel in frame.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolves_resource_indices_without_truncating_filenames() {
        assert_eq!(
            location(r#""C:\A,B\x.dll", -12"#),
            Some((r"C:\A,B\x.dll", -12))
        );
        assert_eq!(location(r"C:\A,B\x.ico"), Some((r"C:\A,B\x.ico", 0)));
        assert_eq!(location(r#""%1",0"#), None);
        assert_eq!(location("@other.dll,-1"), None);
    }
    #[test]
    fn requests_only_an_explicit_packaged_variant() {
        assert_eq!(
            target_frame("logo.targetsize-256.png", 20),
            Some("logo.targetsize-20.png".into())
        );
        assert_eq!(target_frame("logo.scale-200.png", 20), None);
        assert_eq!(target_frame("logo.targetsize-256.png/file.png", 20), None);
    }
}
