//! Bounded local PNGs can be decoded while the folder opens. Keep the
//! Shell's source resolutions and WIC filtering, including edge rounding.
//! A miss always goes back through the normal Windows thumbnail provider.
use crate::shell::content;
use image::{ColorType, ImageDecoder, Limits, codecs::png::PngDecoder};
use std::{
    fs::Metadata,
    io::{Cursor, Read},
    path::Path,
};
use windows::{
    Win32::Graphics::Imaging::{
        GUID_WICPixelFormat32bppRGBA, IWICBitmapSource, IWICImagingFactory, WICBitmapCacheOnLoad,
        WICBitmapInterpolationModeFant, WICBitmapLockWrite,
    },
    core::Interface,
};

// The workers share a small, fixed concurrency limit. Bound compressed data,
// decoder scratch and output separately, even for tiny, highly compressed files.
const FILE_LIMIT: u64 = 1024 * 1024;
const PIXEL_LIMIT: u32 = 1024 * 1024;

pub(super) fn load(
    path: &Path,
    meta: &Metadata,
    side: u32,
    factory: &IWICImagingFactory,
) -> Option<IWICBitmapSource> {
    if meta.len() > FILE_LIMIT || !content::fixed_drive(path) || !content::preview_allowed(path) {
        return None;
    }
    // The handle must still refer to a readable, non-placeholder file with
    // the revision we inspected. Limit I/O even if the file grows in place.
    let mut file = content::open(path, meta)?;
    let mut data = vec![0; meta.len() as usize];
    file.read_exact(&mut data).ok()?;
    let original = decode(&data, factory)?;
    fit(original, side, factory)
}

fn decode(data: &[u8], factory: &IWICImagingFactory) -> Option<IWICBitmapSource> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(4 * 1024 * 1024);
    let mut decoder = PngDecoder::with_limits(Cursor::new(data), limits).ok()?;
    let (w, h) = decoder.dimensions();
    // Windows uses a different cache encoding for RGB. Leave it, animation,
    // embedded color profiles and orientation metadata to the provider.
    if decoder.color_type() != ColorType::Rgba8
        || w.checked_mul(h)? > PIXEL_LIMIT
        || decoder.is_apng().ok()?
        || decoder.icc_profile().ok()?.is_some()
        || decoder.exif_metadata().ok()?.is_some()
    {
        return None;
    }

    // Decode straight into the bitmap. A second full-size buffer for each
    // visible photo would dwarf the memory needed by the finished previews.
    let bitmap =
        unsafe { factory.CreateBitmap(w, h, &GUID_WICPixelFormat32bppRGBA, WICBitmapCacheOnLoad) }
            .ok()?;
    {
        let lock = unsafe { bitmap.Lock(std::ptr::null(), WICBitmapLockWrite.0 as u32) }.ok()?;
        let stride = unsafe { lock.GetStride() }.ok()?;
        let mut data = std::ptr::null_mut();
        let mut len = 0;
        unsafe { lock.GetDataPointer(&mut len, &mut data) }.ok()?;
        if data.is_null() || stride != w * 4 || len != h * stride {
            return None;
        }
        // SAFETY: This is the exclusive lock for the full, tightly packed
        // bitmap. Initialize the entire reported buffer before lending it
        // to the decoder. The slice never outlives the lock.
        let pixels = unsafe {
            data.write_bytes(0, len as usize);
            std::slice::from_raw_parts_mut(data, len as usize)
        };
        decoder.read_image(pixels).ok()?;
    }
    bitmap.cast().ok()
}

fn fit(
    mut source: IWICBitmapSource,
    side: u32,
    factory: &IWICImagingFactory,
) -> Option<IWICBitmapSource> {
    let (mut w, mut h) = (0, 0);
    unsafe { source.GetSize(&mut w, &mut h) }.ok()?;
    let slot = match side {
        0..=32 => 32,
        33..=48 => 48,
        49..=96 => 96,
        97..=256 => 256,
        _ => 768,
    };
    // Windows first fills a cache slot, then fits that bitmap to the
    // requested size. Direct scaling changes fine strokes and odd proportions.
    for edge in [slot, side] {
        if w.max(h) <= edge {
            continue;
        }
        (w, h) = super::adornment::fit_size(w, h, edge);
        let scaler = unsafe { factory.CreateBitmapScaler() }.ok()?;
        unsafe { scaler.Initialize(&source, w, h, WICBitmapInterpolationModeFant) }.ok()?;
        source = scaler.cast().ok()?;
    }
    Some(source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageEncoder, codecs::png::PngEncoder};

    fn sample(w: u32, h: u32, kind: ColorType) -> Vec<u8> {
        let mut bytes = Vec::new();
        let raw = vec![125; (w * h) as usize * usize::from(kind.bytes_per_pixel())];
        PngEncoder::new(&mut bytes)
            .write_image(&raw, w, h, kind.into())
            .unwrap();
        bytes
    }

    #[test]
    fn local_png_uses_the_shell_slots_and_never_enlarges() {
        let _apartment = crate::shell::Apartment::initialize().unwrap();
        let factory = crate::shell_icons::imaging_factory().unwrap();
        let data = sample(257, 131, ColorType::Rgba8);
        let picture = decode(&data, &factory).unwrap();
        // 257×131 first becomes 256×130. The second rounding is
        // observable at 168 pixels, resulting in 85 instead of 86.
        for (side, w, h) in [
            (48, 48, 24),
            (96, 96, 49),
            (144, 144, 73),
            (168, 168, 85),
            (192, 192, 98),
            (240, 240, 122),
            (384, 257, 131),
        ] {
            let fitted = fit(picture.clone(), side, &factory).unwrap();
            let frame = crate::shell_icons::pixels(&factory, &fitted).unwrap();
            assert_eq!(frame.dimensions(), (w, h));
            // The Windows thumbnail cache rounds these partially transparent
            // channels through premultiplied alpha only when it scales.
            let expected = if side < 257 {
                [124, 124, 124, 125]
            } else {
                [125; 4]
            };
            assert_eq!(frame.get_pixel(0, 0).0, expected);
        }
    }

    #[test]
    #[ignore = "compares generated local files against the live Windows thumbnail cache"]
    fn scaled_png_matches_the_windows_thumbnail_cache() {
        use crate::shell_icons::{Artwork, pixels, thumbnails::Batch};
        use std::{fs, io::Write, path::PathBuf};
        struct Sample(PathBuf);
        impl Drop for Sample {
            fn drop(&mut self) {
                let _ = fs::remove_file(&self.0);
            }
        }
        let _apartment = crate::shell::Apartment::initialize().unwrap();
        let factory = crate::shell_icons::imaging_factory().unwrap();
        let mut shell = Batch::default();
        let id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        for (w, h) in [
            (21u32, 14u32),
            (257, 131),
            (300, 401),
            (512, 512),
            (768, 432),
        ] {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!("wf-png-{id}-{w}.png"));
            let mut out = fs::File::create_new(&path).unwrap();
            let file = Sample(path);
            let data = image::RgbaImage::from_fn(w, h, |x, y| {
                let alpha = if w.is_multiple_of(2) {
                    (x + y) as u8
                } else {
                    255
                };
                image::Rgba([
                    (x * 7 + y) as u8,
                    (y * 15) as u8,
                    if (x / 13 + y / 15) % 2 == 0 { 65 } else { 209 },
                    alpha,
                ])
            });
            PngEncoder::new(&mut out)
                .write_image(&data, w, h, ColorType::Rgba8.into())
                .unwrap();
            out.flush().unwrap();
            drop(out);
            let meta = fs::symlink_metadata(&file.0).unwrap();
            for side in [32, 48, 72, 96, 120, 144, 168, 192, 240, 256, 384, 512] {
                // Gallery gets the plain source from IThumbnailCache.
                // The grid adds its shadow after this step.
                let native = shell
                    .load(file.0.as_os_str(), side, Artwork::Gallery, &factory)
                    .unwrap();
                let source = load(&file.0, &meta, side, &factory).unwrap();
                let actual = pixels(&factory, &source).unwrap();
                assert_eq!(
                    actual.dimensions(),
                    native.dimensions(),
                    "{w}x{h}, edge {side}"
                );
                let changed = actual
                    .pixels()
                    .zip(native.pixels())
                    .filter(|(a, b)| a != b)
                    .count();
                assert_eq!(changed, 0, "{w}x{h}, edge {side}");
            }
        }
    }

    #[test]
    fn unexpected_or_expensive_pngs_stay_with_the_shell() {
        let _apartment = crate::shell::Apartment::initialize().unwrap();
        let factory = crate::shell_icons::imaging_factory().unwrap();
        for data in [
            b"not png".to_vec(),
            sample(80, 48, ColorType::Rgb8),
            sample(2049, 1, ColorType::Rgba8),
            sample(1024, 1025, ColorType::Rgba8),
        ] {
            assert!(decode(&data, &factory).is_none());
        }
    }
}
