//! Windows list labels use GDI character advances and ClearType coverage. Cache only
//! visible runs and retain the original cell's accessibility name and truncation policy.
#[path = "list_text/ascii.rs"]
mod ascii;
#[path = "list_text/edit_line.rs"]
mod edit_line;
pub(crate) use edit_line::EditLine;
#[path = "list_text/emphasis.rs"]
mod emphasis;
#[path = "list_text/strips.rs"]
mod strips;
use strips::{Ink, Strips};

use gpui::{
    App, Global, IntoElement, RenderImage, RenderOnce, SharedString, Styled, Window, canvas, px,
};
use image::RgbaImage;
use std::{collections::HashMap, sync::Arc};
use windows::{
    Win32::{
        Foundation::{COLORREF, RECT, SIZE},
        Graphics::Gdi::*,
    },
    core::{PCWSTR, w},
};

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    text: SharedString,
    nominal: bool,
    height: i32,
    ink: u32,
    paper: u32,
}

const MAX_RUNS: usize = 512;
const MAX_VARIANTS: usize = 4;
const MAX_BYTES: usize = 12 * 1024 * 1024;

// A terminal glyph can cover the pixel just beyond its nominal advance.
// Keep both overhangs in the bitmap without charging them to layout.
const BLEED: i32 = 1;

struct Run {
    image: Arc<Ink>,
    end: usize,
    // A drag on a column separator need not redraw the ink between two
    // character boundaries. An unabridged label has no upper bound.
    fits: std::ops::RangeInclusive<i32>,
    used: u64,
    bytes: usize,
}

#[derive(Default)]
struct Runs {
    // The same name can appear in a narrow tree and a wide table in one
    // frame. Keep a small number of distinct cuts under one text key.
    images: HashMap<Key, Vec<Run>>,
    strips: Strips,
    count: usize,
    clock: u64,
    bytes: usize,
}

impl Runs {
    fn lookup(&self, key: &Key, width: i32) -> Option<&Run> {
        self.images
            .get(key)?
            .iter()
            .find(|run| run.fits.contains(&width))
    }

    fn touch(&mut self, key: &Key, width: i32) -> Option<(Arc<Ink>, usize)> {
        self.clock = self.clock.wrapping_add(1);
        let variants = self.images.get_mut(key)?;
        let run = variants.iter_mut().find(|run| run.fits.contains(&width))?;
        run.used = self.clock;
        Some((run.image.clone(), run.end))
    }

    fn insert(&mut self, key: Key, run: Run) -> Vec<Arc<RenderImage>> {
        let mut dropped = Vec::new();
        let variants = self
            .images
            .entry(key)
            .or_insert_with(|| Vec::with_capacity(1));
        self.bytes += run.bytes;
        self.count += 1;
        if variants.len() == MAX_VARIANTS {
            let oldest = variants
                .iter()
                .enumerate()
                .min_by_key(|(_, r)| r.used)
                .unwrap()
                .0;
            let old = variants.swap_remove(oldest);
            self.bytes -= old.bytes;
            self.count -= 1;
            self.strips.release(&old.image, &mut dropped);
        }
        variants.push(run);
        if self.count > MAX_RUNS || self.bytes > MAX_BYTES {
            let mut ordered = self
                .images
                .iter()
                .map(|(key, variants)| {
                    (
                        variants.iter().map(|r| r.used).max().unwrap_or_default(),
                        key.clone(),
                    )
                })
                .collect::<Vec<_>>();
            ordered.sort_unstable_by_key(|(age, _)| *age);
            for (_, key) in ordered {
                if self.count <= MAX_RUNS * 7 / 8 && self.bytes <= MAX_BYTES * 7 / 8 {
                    break;
                }
                if let Some(variants) = self.images.remove(&key) {
                    self.count -= variants.len();
                    for old in variants {
                        self.bytes -= old.bytes;
                        self.strips.release(&old.image, &mut dropped);
                    }
                }
            }
        }
        dropped
    }
}
impl Global for Runs {}

#[derive(IntoElement)]
pub(crate) struct ListText {
    key: Key,
    em: f32,
    table: bool,
    caption: bool,
    available: f32,
    marks: Option<Box<emphasis::Marks>>,
}

pub(crate) fn label(text: SharedString, available: f32, ink: u32, paper: u32) -> ListText {
    ListText {
        em: 12.,
        table: false,
        caption: false,
        marks: None,
        key: Key {
            text,
            nominal: false,
            height: 0,
            ink,
            paper,
        },
        available,
    }
}

impl ListText {
    // Content property names use unkerned GDI advances, also used to
    // calculate the value's origin. Retain shaping for complex scripts.
    pub(crate) fn property_tag(mut self) -> Self {
        self.key.nominal = self.key.text.is_ascii();
        self
    }
    pub(crate) fn highlight(
        mut self,
        ranges: &[std::ops::Range<usize>],
        colors: (u32, u32),
    ) -> Self {
        if !ranges.is_empty() {
            self.marks = Some(Box::new(emphasis::Marks {
                ranges: ranges.to_vec(),
                colors,
            }));
        }
        self
    }
    /// Item names in a scrolling view often share only part of a line.
    /// Other fields (types, dates) tend to repeat as whole strings.
    pub(crate) fn caption(mut self) -> Self {
        self.caption = true;
        self
    }
    pub(crate) fn table(mut self) -> Self {
        self.table = true;
        self
    }
    pub(crate) fn font_size(mut self, points: f32) -> Self {
        self.em = points;
        self
    }
    pub(crate) fn truncated(&mut self, window: &Window, cx: &App) -> bool {
        let scale = window.scale_factor();
        self.key.height = (self.em * scale).round() as i32;
        let width = (self.available * scale).floor() as i32;
        if let Some(run) = cx
            .try_global::<Runs>()
            .and_then(|runs| runs.lookup(&self.key, width))
        {
            return *run.fits.end() < i32::MAX;
        }
        measure_em(&self.key.text, self.em, scale) > self.available
    }
}

/// Windows table cells shift their label baseline down by a physical
/// pixel on high-DPI displays. In-place fields follow the same baseline.
pub(crate) fn table_offset(scale: f32) -> f32 {
    if scale > 1. { 1. / scale } else { 0. }
}

impl RenderOnce for ListText {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scale = window.scale_factor();
        self.key.height = (self.em * scale).round() as i32;
        let key = self.key;
        if key.text.is_empty() || key.text.len() > 32768 {
            return key.text.clone().into_any_element();
        }
        let Some((image, end)) = fitted(&key, self.available, scale, self.caption, cx) else {
            return key.text.clone().into_any_element();
        };
        let (width, height) = (image.width, image.height);
        let bias = if self.table { table_offset(scale) } else { 0. };
        // List cells provide their own side bearings.
        let margin = -(BLEED as f32) / scale;
        let ink = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                image.paint(bounds.origin, bounds, window);
            },
        )
        .relative()
        .top(px(bias))
        .mx(px(margin))
        .flex_none()
        .w(px(width as f32 / scale))
        .h(px(height as f32 / scale));
        if let Some(marks) = self.marks {
            marks.wrap(ink, &key.text[..end], self.em, scale, bias)
        } else {
            ink.into_any_element()
        }
    }
}

/// Measure the original run once. Only the final label ever gets a DIB or a
/// texture, even if a narrow cell conceals hundreds of characters.
fn fitted(
    key: &Key,
    available: f32,
    scale: f32,
    caption: bool,
    cx: &mut App,
) -> Option<(Arc<Ink>, usize)> {
    let width = ((available * scale).floor() as i32).max(0);
    let runs = crate::window_cache::get::<Runs>(cx);
    if let Some(image) = runs.touch(key, width) {
        return Some(image);
    }
    let (pixels, fits, end, advances) = raster(key, width)?;
    let bytes = pixels.as_raw().len();
    let image = if caption {
        runs.strips.store(key, pixels, &advances)
    } else {
        Ink::single(pixels)
    };
    let dropped = runs.insert(
        key.clone(),
        Run {
            image: image.clone(),
            end,
            fits,
            bytes,
            used: runs.clock,
        },
    );
    if !dropped.is_empty() {
        cx.defer(move |cx| {
            for image in dropped {
                cx.drop_image(image, None);
            }
        });
    }
    Some((image, end))
}

/// A short-lived measurer amortizes GDI setup over an entire column.
pub(crate) struct Measurer {
    surface: Surface,
    text: Vec<u16>,
    scale: f32,
}

impl Measurer {
    pub fn new(scale: f32) -> Option<Self> {
        Some(Self {
            surface: Surface::new((12. * scale).round() as i32)?,
            text: Vec::new(),
            scale,
        })
    }
    pub fn width(&mut self, label: &str) -> f32 {
        let dc = self.surface.0;
        let pixels = ascii::measure(dc, self.surface.3, label, |_, _| {}).unwrap_or_else(|| {
            self.text.clear();
            self.text.extend(label.encode_utf16());
            extent(dc, &mut self.text).map_or(0, |size| size.cx)
        });
        pixels as f32 / self.scale
    }
    fn nominal(&mut self, label: &str) -> f32 {
        let dc = self.surface.0;
        let pixels = ascii::nominal(dc, self.surface.3, label).unwrap_or_else(|| {
            self.text.clear();
            self.text.extend(label.encode_utf16());
            let mut size = SIZE::default();
            unsafe { GetTextExtentPoint32W(dc, &self.text, &mut size) }
                .ok()
                .map_or(0, |_| size.cx)
        });
        pixels as f32 / self.scale
    }
    pub(crate) fn line_height(&self) -> Option<f32> {
        let mut size = SIZE::default();
        unsafe { GetTextExtentPoint32W(self.surface.0, &[b'M' as u16], &mut size) }
            .ok()
            .ok()?;
        Some(size.cy as f32 / self.scale)
    }

    /// Byte boundary of the longest prefix that fits. GDI counts UTF-16 units,
    /// so the final grapheme can straddle its cutoff.
    fn prefix(&mut self, label: &str, available: f32) -> usize {
        use unicode_segmentation::UnicodeSegmentation;
        self.text.clear();
        let limit = (available * self.scale).floor() as i32;
        let mut last = 0;
        if ascii::measure(self.surface.0, self.surface.3, label, |i, width| {
            if width <= limit {
                last = i + 1;
            }
        })
        .is_some()
        {
            return last.max(1).min(label.len());
        }
        self.text.extend(label.encode_utf16().take(1024));
        if self.text.is_empty() {
            return 0;
        }
        let mut count = 0;
        let mut size = SIZE::default();
        if !unsafe {
            GetTextExtentExPointW(
                self.surface.0,
                PCWSTR(self.text.as_ptr()),
                self.text.len() as i32,
                (available * self.scale).floor() as i32,
                Some(&mut count),
                None,
                &mut size,
            )
        }
        .as_bool()
        {
            return label.len();
        }
        if label.is_ascii() {
            return (count as usize).clamp(1, label.len());
        }
        let mut units = 0;
        for (byte, cluster) in label.grapheme_indices(true) {
            units += cluster.encode_utf16().count();
            if units > count as usize {
                return if byte == 0 { cluster.len() } else { byte };
            }
        }
        label.len()
    }

    /// Width of the entire formatted paragraph, in device pixels. A space
    /// consumed at a wrap can still contribute to the width of its line.
    /// Measuring the visible slices independently would lose that advance.
    pub(crate) fn wrapped_width_px(&mut self, label: &str, available: f32) -> i32 {
        let width = (available * self.scale).floor().max(1.) as i32;
        let mut rect = RECT {
            right: width,
            ..Default::default()
        };
        self.text.clear();
        self.text.extend(label.encode_utf16().take(1024));
        if self.text.len() == 1024 {
            return width;
        }
        let height = unsafe {
            DrawTextW(
                self.surface.0,
                &mut self.text,
                &mut rect,
                DT_CALCRECT | DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX,
            )
        };
        if height > 0 {
            rect.right.clamp(1, width)
        } else {
            width
        }
    }

    /// Ask the Windows formatter which UTF-16 units it consumes in one
    /// line. The Edit control rules allow breaks between ideographs and
    /// account for adjacent punctuation. Our surface is a private memory
    /// DC. Only the reported length is used, never its drawing.
    fn native_line_end(&mut self, label: &str, available: f32) -> Option<usize> {
        use unicode_segmentation::UnicodeSegmentation;
        // prefix() has already filled this buffer for non-ASCII input.
        // Keep long input bounded and never pass a trailing half-surrogate.
        if self.text.len() >= 1024 {
            return None;
        }
        let mut rect = RECT {
            right: (available * self.scale).floor().max(1.) as i32,
            bottom: (self.line_height()? * self.scale).round() as i32,
            ..Default::default()
        };
        let mut format = DRAWTEXTPARAMS {
            cbSize: size_of::<DRAWTEXTPARAMS>() as u32,
            ..Default::default()
        };
        // DT_MODIFYSTRING is not used. The mutable length output belongs
        // to this call, even though the binding declares its pointer const.
        let height = unsafe {
            DrawTextExW(
                self.surface.0,
                &mut self.text,
                &mut rect,
                DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX,
                Some(&raw mut format),
            )
        };
        let units = format.uiLengthDrawn as usize;
        if height == 0 || units == 0 || units >= self.text.len() {
            return None;
        }
        let mut consumed = 0;
        let mut end = 0;
        for (byte, cluster) in label.grapheme_indices(true) {
            consumed += cluster.encode_utf16().count();
            if consumed > units {
                break;
            }
            if cluster != " " {
                end = byte + cluster.len();
            }
        }
        (end > 0).then_some(end)
    }

    /// End of the visible line, before any spaces assigned to this break.
    /// Use the same word boundary for a static label and its rename field.
    pub(crate) fn line_end(&mut self, label: &str, available: f32) -> usize {
        use unicode_segmentation::UnicodeSegmentation;
        let fit = self.prefix(label, available.max(1.));
        if fit == label.len() {
            return fit;
        }
        if !label.is_ascii()
            && let Some(end) = self.native_line_end(label, available)
        {
            return end;
        }
        if label[fit..].starts_with(' ') {
            return fit;
        }
        let prefix = &label[..fit];
        if prefix.is_ascii() {
            return prefix.rfind(' ').filter(|&i| i > 0).unwrap_or(fit);
        }
        prefix
            .grapheme_indices(true)
            .rev()
            .find_map(|(i, g)| (i > 0 && g == " ").then_some(i))
            .unwrap_or(fit)
    }
}

/// A space with a combining mark is a visible grapheme, never padding.
pub(crate) fn next_line(text: &str, end: usize) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    let tail = &text[end..];
    if !tail.starts_with(' ') {
        return end;
    }
    end + tail.graphemes(true).take_while(|g| *g == " ").count()
}
pub(crate) fn line_height(scale: f32) -> f32 {
    thread_local! {static LAST: std::cell::Cell<(f32,f32)>=const{std::cell::Cell::new((0.,0.))};}
    LAST.with(|cache| {
        let (prev, value) = cache.get();
        if prev == scale {
            return value;
        }
        let value = Measurer::new(scale)
            .and_then(|m| m.line_height())
            .unwrap_or(16.);
        cache.set((scale, value));
        value
    })
}

pub(crate) fn measure(text: &str, scale: f32) -> f32 {
    measure_em(text, 12., scale)
}

/// Content-view fields reserve the sum of the glyph advances, including
/// space saved by kerning when the text is subsequently drawn.
pub(crate) fn nominal_width(text: &str, scale: f32) -> f32 {
    with_metrics(12., scale, |m| m.nominal(text))
}

pub(crate) fn measure_em(text: &str, em: f32, scale: f32) -> f32 {
    with_metrics(em, scale, |m| m.width(text))
}

/// Retain a DC for each of the list's text sizes on this thread. Measuring
/// property captions during a resize should not create a font for each cell.
fn with_metrics<T: Default>(em: f32, scale: f32, measure: impl FnOnce(&mut Measurer) -> T) -> T {
    thread_local! {static METRICS:std::cell::RefCell<[Option<(i32,Measurer)>;2]>=const{std::cell::RefCell::new([None,None])};}
    METRICS.with(|metrics| {
        let mut metrics = metrics.borrow_mut();
        let slot = &mut metrics[usize::from(em != 12.)];
        let height = (em * scale).round() as i32;
        if slot
            .as_ref()
            .is_none_or(|(old, measure)| *old != height || measure.scale != scale)
        {
            *slot = Surface::new(height).map(|surface| {
                (
                    height,
                    Measurer {
                        surface,
                        text: Vec::new(),
                        scale,
                    },
                )
            });
        }
        slot.as_mut()
            .map_or_else(T::default, |(_, font)| measure(font))
    })
}

/// GDI measures UTF-16 code units. Only make cuts on whole graphemes, including
/// combining marks, surrogate pairs and emoji joined with a zero-width joiner.
fn fit(
    text: &str,
    advances: &[i32],
    available: i32,
) -> (usize, i32, std::ops::RangeInclusive<i32>) {
    use unicode_segmentation::UnicodeSegmentation;
    let len = advances.len() - 1;
    let full = advances[len - 1];
    if full <= available {
        return (len, full, full..=i32::MAX);
    }
    let ellipsis = (advances[len] - full).max(1);
    let mut cut = 0;
    let mut width = ellipsis;
    let mut upper = full - 1;
    for glyph in text.graphemes(true) {
        let next = cut + glyph.encode_utf16().count();
        let next_width = advances[next - 1] + ellipsis;
        if next_width > available {
            upper = upper.min(next_width - 1);
            break;
        }
        cut = next;
        width = next_width;
    }
    (cut, width, (if cut == 0 { 0 } else { width })..=upper)
}

const LINE: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(DT_SINGLELINE.0 | DT_NOPREFIX.0);

fn extent(dc: HDC, text: &mut [u16]) -> Option<SIZE> {
    let mut bounds = RECT::default();
    if unsafe { DrawTextW(dc, text, &mut bounds, LINE | DT_CALCRECT) } == 0 {
        return None;
    }
    Some(SIZE {
        cx: bounds.right,
        cy: bounds.bottom,
    })
}

struct Surface(HDC, HFONT, HBITMAP, i32);
impl Surface {
    fn new(height: i32) -> Option<Self> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return None;
            }
            let mut surface = Self(dc, HFONT::default(), HBITMAP::default(), height);
            // The character height, which excludes internal leading.
            surface.1 = CreateFontW(
                -height,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Segoe UI"),
            );
            if surface.1.is_invalid() || SelectObject(dc, surface.1.into()).is_invalid() {
                return None;
            }
            Some(surface)
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // Deleting the DC releases both selections before the objects are deleted.
        unsafe {
            let _ = DeleteDC(self.0);
            if !self.1.is_invalid() {
                let _ = DeleteObject(self.1.into());
            }
            if !self.2.is_invalid() {
                let _ = DeleteObject(self.2.into());
            }
        }
    }
}

type Raster = (RgbaImage, std::ops::RangeInclusive<i32>, usize, Vec<i32>);
fn raster(key: &Key, available: i32) -> Option<Raster> {
    if key.text.is_empty() {
        return None;
    }
    let mut text = key.text.encode_utf16().collect::<Vec<_>>();
    // The native list's end ellipsis is three periods. Segoe UI's single
    // ellipsis glyph has another advance, enough to drop a whole character.
    const DOTS: [u16; 3] = [b'.' as u16; 3];
    let units = text.len();
    text.extend(DOTS);
    let color = |rgb: u32| COLORREF(rgb.swap_bytes() >> 8);
    let mut surface = Surface::new(key.height)?;
    let dc = surface.0;
    // The advances buffer is one i32 per input code unit and includes a
    // trailing ellipsis for measuring the final visible glyph.
    unsafe {
        let mut size = SIZE::default();
        let mut advances = vec![0; text.len()];
        let mut count = 0;
        GetTextExtentExPointW(
            dc,
            PCWSTR(text.as_ptr()),
            text.len() as i32,
            i32::MAX,
            Some(&mut count),
            Some(advances.as_mut_ptr()),
            &mut size,
        )
        .ok()
        .ok()?;
        if count != text.len() as i32 {
            return None;
        }
        // 'fit' expects one cumulative advance for the entire suffix.
        let dots = size.cx - advances[units - 1];
        if key.nominal {
            advances[units] = advances[units - 1] + dots;
        } else if let Some(full) = ascii::measure(dc, key.height, &key.text, |i, w| advances[i] = w)
        {
            advances[units] = full + dots;
        } else {
            let shaped = extent(dc, &mut text[..units])?;
            advances[units - 1] = shaped.cx;
            advances[units] = shaped.cx + dots;
        }
        let (cut, width, fits) = fit(&key.text, &advances[..=units], available);
        let height = size.cy;
        if !(1..=8192).contains(&width) || !(1..=96).contains(&height) {
            return None;
        }
        let trimmed = cut < units;
        let end = if !trimmed {
            key.text.len()
        } else if key.text.is_ascii() {
            cut
        } else {
            let mut units = 0;
            key.text
                .char_indices()
                .find(|(_, ch)| {
                    units += ch.len_utf16();
                    units > cut
                })
                .map_or(key.text.len(), |(byte, _)| byte)
        };
        let width = width + 2 * BLEED;
        text.truncate(cut);
        if trimmed {
            text.extend(DOTS);
        }
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let info = BITMAPINFO {
            bmiHeader: header,
            ..Default::default()
        };
        surface.2 = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        if bits.is_null() || SelectObject(dc, surface.2.into()).is_invalid() {
            return None;
        }
        SetBkColor(dc, color(key.paper));
        SetTextColor(dc, color(key.ink));
        let mut rect = RECT {
            right: width,
            bottom: height,
            ..Default::default()
        };
        ExtTextOutW(dc, 0, 0, ETO_OPAQUE, Some(&rect), PCWSTR::null(), 0, None)
            .ok()
            .ok()?;
        rect.left = BLEED;
        rect.right -= BLEED;
        if key.nominal {
            TextOutW(dc, BLEED, 0, &text).ok().ok()?;
        } else if DrawTextW(dc, &mut text, &mut rect, LINE | DT_NOCLIP) == 0 {
            return None;
        }
        GdiFlush().ok().ok()?;
        let mut data =
            std::slice::from_raw_parts(bits.cast::<u8>(), (width * height * 4) as usize).to_vec();
        // Convert ClearType on the resting surface to straight alpha, leaving the space
        // between letters transparent for selection, hover and drag fills.
        let bg = key.paper.to_le_bytes();
        for p in data.as_chunks_mut::<4>().0 {
            let mut alpha = 0;
            for i in 0..3 {
                let (v, b) = (p[i] as u32, bg[i] as u32);
                let value = if v > b {
                    ((v - b) * 255).div_ceil(255 - b)
                } else if v < b {
                    ((b - v) * 255).div_ceil(b)
                } else {
                    0
                };
                alpha = alpha.max(value);
            }
            if alpha > 0 {
                for i in 0..3 {
                    let v = p[i] as u32 * 255 - bg[i] as u32 * (255 - alpha);
                    p[i] = ((v + alpha / 2) / alpha).min(255) as u8;
                }
            }
            p[3] = alpha as u8;
        }
        advances.truncate(cut);
        RgbaImage::from_raw(width as u32, height as u32, data)
            .map(|pixels| (pixels, fits, end, advances))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_keep_whole_graphemes_and_stable_width_ranges() {
        let text = "Ae\u{301}🗂B";
        let advances = [6, 12, 12, 20, 20, 26, 32];
        for (space, units, pixels, range) in [
            (0, 0, 6, 0..=11),
            (13, 1, 12, 12..=17),
            (19, 3, 18, 18..=25),
            (26, 6, 26, 26..=i32::MAX),
        ] {
            assert_eq!(fit(text, &advances, space), (units, pixels, range));
        }
    }

    #[test]
    fn native_end_ellipsis_leaves_room_for_the_last_visible_letter() {
        let key = Key {
            nominal: false,
            text: "name (Notes for design review)".into(),
            height: 24,
            ink: 0,
            paper: 0xFFFFFF,
        };
        let (image, fits, _, _) = raster(&key, 122).unwrap();
        assert_eq!(image.width(), 121 + 2 * BLEED as u32);
        assert_eq!(fits, 121..=128);
    }

    #[test]
    fn different_widths_of_one_name_can_stay_visible_together() {
        let key = Key {
            nominal: false,
            text: "Shared folder".into(),
            height: 24,
            ink: 0xFFFFFF,
            paper: 0x191919,
        };
        let mut runs = Runs::default();
        for (time, width) in [2000, 80, 47, 104].into_iter().enumerate() {
            let (pixels, fits, end, _) = raster(&key, width).unwrap();
            let bytes = pixels.as_raw().len();
            let image = Ink::single(pixels);
            assert!(
                runs.insert(
                    key.clone(),
                    Run {
                        image,
                        end,
                        fits,
                        bytes,
                        used: time as u64
                    }
                )
                .is_empty()
            );
        }
        for width in [80, 47, 104, 2000] {
            assert!(runs.touch(&key, width).is_some());
        }
        let (pixels, fits, end, _) = raster(&key, 17).unwrap();
        let bytes = pixels.as_raw().len();
        let image = Ink::single(pixels);
        assert_eq!(
            runs.insert(
                key.clone(),
                Run {
                    image,
                    end,
                    fits,
                    bytes,
                    used: 5
                }
            )
            .len(),
            1
        );
        assert_eq!(runs.count, MAX_VARIANTS);
        assert!(runs.lookup(&key, 80).is_none());
        assert!(runs.lookup(&key, 2000).is_some());
        assert_eq!(
            runs.bytes,
            runs.images[&key].iter().map(|r| r.bytes).sum::<usize>()
        );
    }

    #[test]
    fn only_the_visible_ink_of_long_paths_gets_rasterized() {
        let key = Key {
            nominal: false,
            text: "Name ".repeat(1000).into(),
            height: 24,
            ink: 0xFFFFFF,
            paper: 0x191919,
        };
        let (pixels, fits, end, _) = raster(&key, 238).unwrap();
        assert!(pixels.width() <= 238 + 2 * BLEED as u32 && pixels.width() > 150);
        assert!((1..key.text.len()).contains(&end));
        assert!(fits.contains(&238));
        assert!(pixels.pixels().any(|p| p.0[3] != 0));
    }
}
