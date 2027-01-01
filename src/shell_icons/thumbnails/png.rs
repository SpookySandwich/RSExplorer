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
