//! Thumbnail frames are installed Windows artwork. Keep one copy of each
//! frame needed by a batch. A cache of rendered file icons must never own a
//! frame, a Shell handle or an open source file.
use super::{Artwork, IWICImagingFactory, RgbaImage, alpha_bounds, imageops, load_resource};
use crate::shell::preview::Treatment;
use image::imageops::FilterType;
use std::collections::HashMap;

const SHADOW: u32 = 191;
const STANDARD: u32 = 193;
const WIDE: u32 = 194;

#[derive(Default)]
pub(super) struct Frames(HashMap<(u32, u32), Option<RgbaImage>>);

impl Frames {
    fn shadow(&mut self, side: u32, factory: &IWICImagingFactory) -> Option<&RgbaImage> {
        let edge = match side {
            0..=32 => 32,
            33..=48 => 48,
            49..=96 => 96,
            _ => 256,
        };
        self.resource(SHADOW, edge, factory)
    }

    pub(super) fn render_picture(
        &mut self,
        source: &super::IWICBitmapSource,
        side: u32,
        artwork: Artwork,
        factory: &IWICImagingFactory,
    ) -> Option<RgbaImage> {
        let shadow = self.shadow(side, factory);
        let edge = shadow
            .and_then(|frame| margins(frame, side))
            .map_or(side, |(before, after)| side - before - after);
        let (mut w, mut h) = (0, 0);
        unsafe { source.GetSize(&mut w, &mut h) }.ok()?;
        if w.min(h) == 0 || w.max(h) > 2048 {
            return None;
        }
        let mut limit = None;
        let image = if w.max(h) > edge {
            let (width, height) = if w.max(h) <= side {
                // Opening a directory reserves the full icon slot. WIC
                // samples the slot bitmap once, directly into the aperture.
                fit_aperture(w, h, edge)
            } else {
                fit_size(w, h, edge)
            };
            if artwork == Artwork::Fitted && w > side && w > h {
                // In a measured row the slot-sized Shell image sets the
                // baseline. A larger cached source can round one pixel
                // taller. Fit the entire shadow into the measured space.
                let (_, slot_height) = fit_size(w, h, side);
                let (_, available) = fit_aperture(side, slot_height, edge);
                if available < height {
                    limit = Some(available + side - edge);
                }
            }
            super::scaled_pixels(factory, source, width, height)
                .or_else(|| super::pixels(factory, source))?
        } else {
            super::pixels(factory, source)?
        };
        let framed = picture(&image, side, artwork, shadow);
        Some(match limit {
            Some(height) => fit_frame(framed, height),
            None => framed,
        })
    }

    fn resource(&mut self, id: u32, edge: u32, factory: &IWICImagingFactory) -> Option<&RgbaImage> {
        self.0
            .entry((id, edge))
            .or_insert_with(|| {
                load_resource(
                    &format!(r"%SystemRoot%\System32\imageres.dll,-{id}"),
                    edge,
                    factory,
                )
                .filter(|frame| frame.dimensions() == (edge, edge))
            })
            .as_ref()
    }

    pub(super) fn render(
        &mut self,
        image: RgbaImage,
        side: u32,
        artwork: Artwork,
        video: bool,
        factory: &IWICImagingFactory,
    ) -> RgbaImage {
        let inline = artwork == Artwork::Inline;
        if video && image.width() > image.height() && side >= 32 {
            let wide = u64::from(image.width()) * 2 >= u64::from(image.height()) * 3;
            let edge = match side {
                0..=32 => 32,
                33..=40 => 40,
                41..=48 => 48,
                49..=96 => 64,
                _ => 256,
            };
            if let Some(frame) = self.resource(if wide { WIDE } else { STANDARD }, edge, factory)
                && let Some(composite) = filmstrip(
                    &image,
                    side,
                    if inline { Film::Inline } else { Film::Grid },
                    frame,
                )
            {
                return composite;
            }
        }
        // Keep the Shell's alpha. The same artwork is used on the ordinary,
        // hovered and selected backgrounds, as well as in light mode.
        let source = self.shadow(side, factory);
        picture(&image, side, artwork, source)
    }
}

/// Already-composited folder artwork has its own transparent margins.
pub(super) fn folder(image: RgbaImage, side: u32) -> RgbaImage {
    if image.dimensions() == (side, side) {
        return image;
    }
    let (w, h) = fit(&image, side);
    let image = imageops::resize(&image, w, h, FilterType::Triangle);
    if w == side && h == side {
        return image;
    }
    let mut out = RgbaImage::new(side, side);
    imageops::overlay(
        &mut out,
        &image,
        i64::from((side - w) / 2),
        i64::from((side - h) / 2),
    );
    out
}

fn fit(image: &RgbaImage, edge: u32) -> (u32, u32) {
    fit_size(image.width(), image.height(), edge)
}

pub(super) fn fit_size(width: u32, height: u32, edge: u32) -> (u32, u32) {
    let original = width.max(height);
    let dimension = |n: u32| ((n * edge + original / 2) / original).clamp(1, edge);
    (dimension(width), dimension(height))
}

// Keep the slot's scale at display precision until converting each edge
// to a pixel. At 2×, 72 inside 96 becomes 67 inside 90, while 160 inside
// 256 becomes 153 inside 244. An integer half-up rule misses one of them.
fn fit_aperture(width: u32, height: u32, edge: u32) -> (u32, u32) {
    let ratio = f64::from(width.max(height) as f32 / edge as f32);
    let dimension = |n: u32| ((f64::from(n) / ratio).round() as u32).clamp(1, edge);
    (dimension(width), dimension(height))
}

fn fit_frame(frame: RgbaImage, height: u32) -> RgbaImage {
    let (side, old_height) = frame.dimensions();
    if height == 0 || height >= old_height {
        return frame;
    }
    let width = (side * height / old_height).max(1);
    let fitted = imageops::resize(&frame, width, height, FilterType::Nearest);
    let mut output = RgbaImage::new(side, height);
    imageops::replace(&mut output, &fitted, i64::from((side - width) / 2), 0);
    output
}

/// The installed shadows are 32, 48, 96 and 256 pixels. Trim inside their
/// straight sides, preserving the corners and the thickness at each size.
/// The unused, transparent centre is the aperture for the picture.
fn margins(frame: &RgbaImage, side: u32) -> Option<(u32, u32)> {
    let edge = frame.width();
    let centre = edge / 2;
    let ink = |x| frame.get_pixel(x, centre)[3] != 0;
    if edge < 16 || frame.height() != edge || ink(centre) {
        return None;
    }
    let left = (0..centre).rev().find(|&x| ink(x)).map_or(0, |x| x + 1);
    let end = (centre..edge).find(|&x| ink(x))?;
    let right = edge - end;
    (left + right < side / 2 && left + right < centre).then_some((left, right))
}

pub(super) fn picture(
    image: &RgbaImage,
    side: u32,
    artwork: Artwork,
    source: Option<&RgbaImage>,
) -> RgbaImage {
    let stencil =
        source.and_then(|frame| margins(frame, side).map(|(left, right)| (frame, left, right)));
    let (before, after) = stencil.map_or((0, 0), |(_, a, b)| (a, b));
    let edge = side - before - after;
    // The Shell never enlarges the original. A small image keeps the
    // same baseline and shadow thickness as a full-width preview.
    let (w, h) = if image.width().max(image.height()) <= edge {
        image.dimensions()
    } else {
        fit(image, edge)
    };
    let x = (edge - w) / 2;
    // A grid can align pictures on a common baseline after decoding.
    // Keep the true framed height instead of uploading transparent rows
    // that hide the aspect ratio. Inline and fixed slots stay square.
    let (y, canvas_height) = match artwork {
        Artwork::Grid | Artwork::Fitted => (0, h + before + after),
        Artwork::Inline => ((edge - h) / 2, side),
        _ => (edge - h, side),
    };
    let mut out = RgbaImage::new(side, canvas_height);
    if let Some((frame, _, _)) = stencil {
        let sample = |v, total| sample(v, total, frame.width());
        let width = w + before + after;
        let height = h + before + after;
        for j in 0..height {
            let sy = sample(j, height);
            // The middle of the frame is the photo. Only visit the two
            // narrow shadow strips there, never the interior pixels.
            let mut draw = |i| out.put_pixel(x + i, y + j, *frame.get_pixel(sample(i, width), sy));
            if (before..before + h).contains(&j) {
                (0..before).for_each(&mut draw);
                (before + w..width).for_each(draw);
            } else {
                (0..width).for_each(draw);
            }
        }
    }
    let resized;
    let image = if image.dimensions() == (w, h) {
        image
    } else {
        resized = imageops::resize(image, w, h, FilterType::Triangle);
        &resized
    };
    imageops::replace(
        &mut out,
        image,
        i64::from(x + before),
        i64::from(y + before),
    );
    out
}

/// The matching pixel of the frame: its corners keep their size and only its
/// straight middle is drawn out.
fn sample(v: u32, total: u32, len: u32) -> u32 {
    let radius = (total / 2).min(len / 2);
    if v < radius {
        v
    } else if v >= total - radius {
        len - (total - v)
    } else {
        len / 2
    }
}

/// A picture as the preview pane shows it: as large as its box allows, but
/// never enlarged, in the frame its type has.
pub(crate) struct Mounted {
    pub(crate) pixels: RgbaImage,
    /// Its place in the pane, in device pixels.
    pub(crate) left: i32,
    pub(crate) top: i32,
}

/// The pane's box for a picture: its width and height, and where it starts.
fn pane_box(pane: (u32, u32), scale: f32) -> Option<((u32, u32), (i32, i32))> {
    let points = |value: f32| (value * scale).round() as u32;
    let (left, edge) = (points(18.), points(4.));
    let width = pane.0.checked_sub(left + edge).filter(|&w| w > 0)?;
    let height = pane.1.checked_sub(2 * edge).filter(|&h| h > 0)?;
    Some(((width, height), (left as i32, edge as i32)))
}

/// How a picture fills the pane's box.
#[derive(Debug, PartialEq)]
struct Fit {
    /// The picture's own size.
    image: (u32, u32),
    /// The size it is drawn at, together with its margin.
    whole: (u32, u32),
    /// Where that starts in the box.
    place: (i32, i32),
}

/// File Explorer's arithmetic: a side times one number over another, to the
/// nearest whole pixel.
fn scaled(side: u32, by: u32, over: u32) -> u32 {
    let (side, by, over) = (u64::from(side), u64::from(by), u64::from(over.max(1)));
    ((2 * side * by + over) / (2 * over)).max(1) as u32
}

/// How many times larger than its room a picture is, in whole thousandths, and
/// whether its width decides that. The height does when both are alike.
fn zoom(size: (u32, u32), room: (u32, u32)) -> (u32, bool) {
    let across = u64::from(size.0) * u64::from(room.1);
    let down = u64::from(size.1) * u64::from(room.0);
    if across > down {
        (scaled(size.0, 1000, room.0), true)
    } else {
        (scaled(size.1, 1000, room.1), false)
    }
}

/// The size at which a picture fills its room. For the rounded thousandths it
/// can be some pixels more or less.
fn filled(size: (u32, u32), room: (u32, u32)) -> (u32, u32) {
    let (thousandths, _) = zoom(size, room);
    (
        scaled(size.0, 1000, thousandths),
        scaled(size.1, 1000, thousandths),
    )
}

/// Half of what is left, without its fraction even when it is less than none.
fn half(room: u32, side: u32) -> i32 {
    (room as i32 - side as i32) / 2
}

/// The size a picture is drawn at with its frame, and where that starts in the
/// room. File Explorer fits the bare picture into the room and the framed one
/// into that, and never enlarges it. As it does so in thousandths, a small
/// picture can end up some pixels beside the middle.
fn laid_out(image: (u32, u32), framed: (u32, u32), room: (u32, u32)) -> ((u32, u32), (i32, i32)) {
    let bare = filled(image, room);
    let start = match zoom(image, room) {
        (_, true) => (0, half(room.1, bare.1)),
        (_, false) => (half(room.0, bare.0), 0),
    };
    let bare = filled(image, bare);
    let whole = match zoom(framed, bare) {
        (thousandths, true) => (bare.0, scaled(framed.1, 1000, thousandths)),
        (thousandths, false) => (scaled(framed.0, 1000, thousandths), bare.1),
    };
    let fits = framed.0 <= whole.0 && framed.1 <= whole.1;
    let drawn = if fits { framed } else { whole };
    let left = start.0 + half(bare.0, whole.0) + half(whole.0, drawn.0);
    (drawn, (left, start.1 + half(bare.1, drawn.1)))
}

/// A picture in the pane's box. It is made small enough to have its margin in
/// the box before the two are laid out.
fn mounted_size(image: (u32, u32), room: (u32, u32), margin: u32) -> Option<Fit> {
    let inner = |side: u32| side.checked_sub(margin).filter(|&side| side > 0);
    let aperture = (inner(room.0)?, inner(room.1)?);
    let fitted = if image.0 <= aperture.0 && image.1 <= aperture.1 {
        image
    } else {
        filled(image, aperture)
    };
    let framed = (fitted.0 + margin, fitted.1 + margin);
    let (whole, place) = laid_out(image, framed, room);
    Some(Fit {
        image: fitted,
        whole,
        place,
    })
}

/// The size of a video's film round the whole video: how wide the artwork is
/// drawn, and how high it is with its empty rows. It is flattened for a video
/// wider than it was made for.
fn film_size(video: (u32, u32), rows: u32) -> (u32, u32) {
    let (w, h) = (f64::from(video.0), f64::from(video.1));
    let made_for = if video.0 * 2 >= video.1 * 3 {
        1.9535
    } else {
        1.4135
    };
    let height = f64::from(rows) / ARTWORK * (made_for * h / w).min(1.);
    (video.0, ((w * height) as u32).max(1))
}

impl Frames {
    pub(super) fn mount(
        &mut self,
        image: &RgbaImage,
        pane: (u32, u32),
        scale: f32,
        treatment: Treatment,
        factory: &IWICImagingFactory,
    ) -> Option<Mounted> {
        let (room, origin) = pane_box(pane, scale)?;
        if treatment == Treatment::Film && image.width() > image.height() {
            let wide = image.width() * 2 >= image.height() * 3;
            if let Some(frame) = self.resource(if wide { WIDE } else { STANDARD }, 256, factory)
                && let Some((pixels, place)) = mounted_film(image, room, frame)
            {
                return Some(Mounted {
                    left: origin.0 + place.0,
                    top: origin.1 + place.1,
                    pixels,
                });
            }
        }
        let frame = match treatment {
            Treatment::Bare => None,
            Treatment::Photo | Treatment::Film => self.resource(SHADOW, 256, factory),
        };
        let (before, after) = frame
            .and_then(|frame| margins(frame, 256))
            .unwrap_or_default();
        let margin = before + after;
        let fit = mounted_size(image.dimensions(), room, margin)?;
        let (w, h) = fit.image;
        let mut pixels = RgbaImage::new(w + margin, h + margin);
        if let Some(frame) = frame.filter(|_| margin > 0) {
            for (x, y, pixel) in pixels.enumerate_pixels_mut() {
                let (sx, sy) = (
                    sample(x, w + margin, frame.width()),
                    sample(y, h + margin, frame.height()),
                );
                *pixel = *frame.get_pixel(sx, sy);
            }
        }
        let resized;
        let image = if image.dimensions() == (w, h) {
            image
        } else {
            resized = imageops::resize(image, w, h, FilterType::Triangle);
            &resized
        };
        imageops::replace(&mut pixels, image, i64::from(before), i64::from(before));
        if pixels.dimensions() != fit.whole {
            // Whole rows and columns are left out, as in File Explorer.
            pixels = imageops::resize(&pixels, fit.whole.0, fit.whole.1, FilterType::Nearest);
        }
        Some(Mounted {
            pixels,
            left: origin.0 + fit.place.0,
            top: origin.1 + fit.place.1,
        })
    }
}

/// Use the transparent window in the icon, not the sprocket perforations,
/// to find the image area. Reject unfamiliar artwork instead of placing
/// a thumbnail underneath an opaque system icon.
fn opening(frame: &RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let (left, top, right, bottom) = alpha_bounds(frame)?;
    let x = (right + left) / 2;
    let y = (top + bottom) / 2;
    let ink = |x, y| frame.get_pixel(x, y)[3] >= 128;
    if ink(x, y) {
        return None;
    }
    let x1 = (left..x).rev().find(|&a| ink(a, y))? + 1;
    let x2 = (x..=right).find(|&a| ink(a, y))?;
    let y1 = (top..y).rev().find(|&b| ink(x, b))? + 1;
    let y2 = (y..=bottom).find(|&b| ink(x, b))?;
    (x2 - x1 >= frame.width() / 2 && y2 - y1 >= frame.height() / 4).then_some((x1, y1, x2, y2))
}

/// The size of the large artwork, and the rows below the film that count as
/// part of it.
const ARTWORK: f64 = 256.;
const EMPTY_ROWS: u32 = 9;
/// How far the video reaches behind the film, in the artwork's pixels.
const EDGE_BESIDE: f64 = 2.;
const EDGE_BELOW: f64 = 5.5;

/// The pane adds the artwork's colours to what lies under them, as if they
/// had been multiplied by their alpha already. Its film is lighter for it.
fn brighten(pixel: &mut image::Rgba<u8>) {
    let alpha = u16::from(pixel[3]);
    for channel in &mut pixel.0[..3] {
        if let Some(value) = (u16::from(*channel) * 255).checked_div(alpha) {
            *channel = value.min(255) as u8;
        }
    }
}

/// A video in its film, as the pane shows it. Whole rows and columns of the
/// artwork are left out or repeated, and the video keeps the size it would
/// have without a film, with its edges behind it. Below the flat film of a very
/// wide video they come out again, as they do in File Explorer.
fn mounted_film(
    image: &RgbaImage,
    room: (u32, u32),
    frame: &RgbaImage,
) -> Option<(RgbaImage, (i32, i32))> {
    let (x1, y1, x2, y2) = opening(frame)?;
    let (_, _, _, bottom) = alpha_bounds(frame)?;
    let rows = (bottom + EMPTY_ROWS).min(frame.height());
    let film = film_size(image.dimensions(), rows);
    let ((side, total), place) = laid_out(image.dimensions(), film, room);
    // The first pixel drawn from this row or column of the artwork.
    let first = |at: u32, drawn: u32, of: u32| {
        let exact = f64::from(at) * f64::from(drawn) / f64::from(of) - 0.5;
        exact.ceil().max(0.) as u32
    };
    let across = |x: u32| first(x, side, frame.width());
    let down = |y: u32| first(y, total, rows);
    let artwork = |pixels: f64| (pixels * f64::from(side) / ARTWORK).round() as u32;
    let (beside, below) = (artwork(EDGE_BESIDE), artwork(EDGE_BELOW));
    let (left, top) = (across(x1).checked_sub(beside)?, down(y1));
    let width = (across(x2) + beside).checked_sub(left).filter(|&w| w > 0)?;
    let height = (down(y2) + below).checked_sub(top).filter(|&h| h > 0)?;
    let mut output = RgbaImage::new(side, total);
    // Its middle stays half a pixel of the artwork below that of the window,
    // however far it reaches behind the film.
    let low = below as f32 / 2. - side as f32 / ARTWORK as f32 / 2.;
    let least = side as f32 / image.width() as f32;
    let video = cropped(image, width, height, least, low);
    imageops::replace(&mut output, &video, i64::from(left), i64::from(top));
    let art = imageops::crop_imm(frame, 0, 0, frame.width(), rows);
    let mut art = imageops::resize(&*art, side, total, FilterType::Nearest);
    art.pixels_mut().for_each(brighten);
    imageops::overlay(&mut output, &art, 0, 0);
    Some((output, place))
}

/// Covers this area with the video, without stretching it and at no less than
/// this scale. The middle of the area shows what is so many pixels below the
/// middle of the video.
fn cropped(image: &RgbaImage, width: u32, height: u32, least: f32, low: f32) -> RgbaImage {
    let ratio = (width as f32 / image.width() as f32)
        .max(height as f32 / image.height() as f32)
        .max(least);
    let w = ((width as f32 / ratio).round() as u32).clamp(1, image.width());
    let h = ((height as f32 / ratio).round() as u32).clamp(1, image.height());
    let spare = image.height() - h;
    let y = ((spare as f32 / 2. + low / ratio).floor().max(0.) as u32).min(spare);
    let x = (image.width() - w) / 2;
    let crop = imageops::crop_imm(image, x, y, w, h);
    imageops::resize(&*crop, width, height, FilterType::Triangle)
}

/// Where a video's film goes: the foot of a slot, or the middle of a row.
#[derive(Clone, Copy, PartialEq)]
enum Film {
    Grid,
    Inline,
}

fn filmstrip(image: &RgbaImage, side: u32, film: Film, frame: &RgbaImage) -> Option<RgbaImage> {
    let (x1, y1, x2, y2) = opening(frame)?;
    let (_, top, _, bottom) = alpha_bounds(frame)?;
    let scale = side as f32 / frame.width() as f32;
    let aspect = image.width() as f32 / image.height() as f32;
    let yscale = scale * (1.9 / aspect).clamp(0.4, 1.);
    let horizontal = |x: u32| (x as f32 * scale).round() as u32;
    let vertical = |y: u32| ((y - top) as f32 * yscale).round() as u32;
    let h = vertical(bottom + 1).clamp(1, side);
    let below = (side / 32).max(3);
    let origin = match film {
        Film::Grid => side.saturating_sub(h + below),
        Film::Inline => (side - h) / 2,
    };
    let left = horizontal(x1);
    let width = horizontal(x2) - left;
    let height = vertical(y2) - vertical(y1);
    if width == 0 || height == 0 {
        return None;
    }
    let mut output = RgbaImage::new(side, side);
    // Cover the aperture, cropping around its centre without stretching.
    let video = cropped(image, width, height, 0., 0.);
    imageops::replace(
        &mut output,
        &video,
        i64::from(left),
        i64::from(origin + vertical(y1)),
    );
    let art = imageops::crop_imm(frame, 0, top, frame.width(), bottom - top + 1);
    let art = imageops::resize(&*art, side, h, FilterType::Triangle);
    imageops::overlay(&mut output, &art, 0, i64::from(origin));
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// What File Explorer's pane shows at 100%, whose box is 385 by 724 and
    /// starts at 18, 4: each picture's size inside its frame, and its place.
    #[test]
    fn a_framed_picture_has_explorers_size_and_place() {
        for (image, size, place) in [
            ((2000, 2000), (373, 373), (22, 177)),
            ((2000, 1500), (369, 277), (24, 225)),
            ((2000, 1125), (364, 205), (26, 261)),
            ((1500, 2000), (373, 497), (22, 115)),
            ((1000, 2000), (350, 700), (33, 14)),
            ((1000, 700), (369, 258), (24, 235)),
            ((1000, 400), (356, 142), (30, 293)),
            ((1000, 300), (349, 105), (34, 312)),
            ((1000, 200), (330, 66), (44, 331)),
            ((1000, 50), (229, 12), (92, 358)),
            ((400, 100), (341, 85), (38, 322)),
            ((100, 1000), (62, 618), (177, 53)),
            ((200, 1000), (133, 670), (142, 29)),
            ((666, 2000), (229, 689), (94, 19)),
            ((300, 720), (290, 696), (63, 16)),
            ((380, 300), (370, 292), (23, 218)),
            ((385, 300), (369, 288), (24, 220)),
            ((390, 300), (369, 284), (24, 222)),
            ((370, 300), (370, 300), (23, 214)),
            ((360, 300), (360, 300), (28, 213)),
            ((200, 100), (200, 100), (108, 313)),
            ((400, 40), (290, 29), (61, 350)),
            ((1000, 100), (298, 30), (60, 349)),
            ((500, 400), (369, 296), (24, 216)),
            ((100, 800), (79, 634), (169, 45)),
            ((300, 700), (298, 696), (59, 15)),
            ((16, 16), (16, 16), (199, 355)),
            ((33, 33), (33, 33), (192, 347)),
            ((48, 30), (48, 30), (183, 349)),
        ] {
            let fit = mounted_size(image, (385, 724), 12).unwrap();
            // The columns of the framed picture that are left, but not those
            // of its frame, and how many of those come first.
            let left = |whole: u32, side: u32| {
                let from = |i: u32| ((i as f32 + 0.5) * (side + 12) as f32 / whole as f32) as u32;
                let own = |i: &u32| (4..4 + side).contains(&from(*i));
                let first = (0..whole).find(own).unwrap();
                ((0..whole).filter(own).count() as u32, first as i32)
            };
            let (width, before) = left(fit.whole.0, fit.image.0);
            let (height, above) = left(fit.whole.1, fit.image.1);
            assert_eq!((width, height), size, "{image:?} {fit:?}");
            let found = (18 + fit.place.0 + before, 4 + fit.place.1 + above);
            assert_eq!(found, place, "{image:?} {fit:?}");
        }
    }

    /// The same at 200%, whose box is 770 by 1449 and starts at 36, 8. These are
    /// not made smaller, so the frame is four pixels round the picture's place.
    #[test]
    fn a_small_picture_is_beside_the_middle_where_explorer_has_it() {
        for (image, place) in [
            ((640, 400), (98, 530)),
            ((500, 400), (168, 530)),
            ((500, 200), (169, 630)),
            ((400, 800), (218, 330)),
            ((400, 300), (219, 580)),
            ((300, 700), (268, 380)),
            ((300, 720), (269, 370)),
            ((200, 1000), (319, 230)),
            ((100, 100), (368, 680)),
            ((60, 40), (388, 710)),
            ((48, 48), (396, 706)),
            ((48, 30), (397, 715)),
            ((35, 35), (406, 712)),
            ((32, 32), (398, 714)),
            ((25, 25), (412, 718)),
            ((22, 22), (402, 719)),
            ((18, 18), (416, 721)),
            ((17, 17), (412, 722)),
            ((16, 16), (406, 722)),
        ] {
            let fit = mounted_size(image, (770, 1449), 12).unwrap();
            assert_eq!(fit.whole, (image.0 + 12, image.1 + 12), "{image:?}");
            let found = (40 + fit.place.0, 12 + fit.place.1);
            assert_eq!(found, place, "{image:?} {fit:?}");
        }
        // One pixel high, one that is all frame, and one that needs no rounding.
        assert!(mounted_size((9000, 1), (770, 1449), 12).is_some());
        assert!(mounted_size((1, 1), (9000, 9000), 12).is_some());
        let square = mounted_size((2048, 2048), (770, 1449), 12).unwrap();
        assert_eq!((square.whole, square.place), ((770, 770), (0, 339)));
    }

    #[test]
    fn a_picture_without_a_frame_fills_the_box_but_is_not_enlarged() {
        for (image, size, place) in [
            ((2000, 2000), (385, 385), (0, 169)),
            ((1000, 2000), (362, 724), (11, 0)),
            ((1000, 100), (385, 39), (0, 342)),
            ((100, 1000), (72, 720), (156, 0)),
            ((640, 480), (385, 289), (0, 217)),
            ((700, 1000), (385, 550), (0, 87)),
            ((380, 300), (380, 300), (2, 212)),
            ((320, 200), (320, 200), (32, 261)),
            ((100, 100), (100, 100), (142, 311)),
            ((50, 500), (50, 500), (167, 110)),
        ] {
            let fit = mounted_size(image, (385, 724), 0).unwrap();
            assert_eq!((fit.whole, fit.place), (size, place), "{image:?}");
        }
        assert_eq!(mounted_size((10, 10), (8, 8), 12), None);
        // At 200%.
        for (image, place) in [
            ((60, 40), (354, 704)),
            ((61, 41), (355, 704)),
            ((100, 100), (334, 674)),
            ((101, 101), (335, 674)),
            ((320, 200), (224, 624)),
        ] {
            let fit = mounted_size(image, (770, 1449), 0).unwrap();
            assert_eq!((fit.whole, fit.place), (image, place), "{image:?}");
        }
    }

    /// The film's visible width in File Explorer's pane at 100% and at 200%.
    /// The artwork's film is 248 of its 256 columns wide, and the two kinds
    /// count 149 and 199 rows.
    #[test]
    fn a_film_fits_the_room_of_its_video() {
        for (video, widths) in [
            ((1920, 1080), [361, 721]),
            ((1280, 672), [336, 673]),
            ((1280, 640), [328, 657]),
            ((1280, 536), [328, 657]),
            ((640, 480), [360, 620]),
            ((1280, 914), [343, 685]),
            ((1280, 854), [340, 680]),
            ((1000, 900), [373, 746]),
            ((320, 240), [310, 310]),
        ] {
            let rows = if video.0 * 2 >= video.1 * 3 { 149 } else { 199 };
            for (room, width) in [((385, 724), widths[0]), ((770, 1449), widths[1])] {
                let ((side, _), _) = laid_out(video, film_size(video, rows), room);
                let seen = (side as f32 * 248. / 256.).round() as i32;
                assert!((seen - width).abs() <= 1, "{video:?} {room:?} {seen}");
            }
        }
    }

    #[test]
    fn a_video_is_cropped_about_its_middle_or_below_it() {
        // Each row has its own number for a colour.
        let video = RgbaImage::from_fn(100, 200, |_, y| Rgba([y as u8, 0, 0, 255]));
        let first = |least, low| cropped(&video, 100, 100, least, low).get_pixel(0, 0)[0];
        assert_eq!(first(0., 0.), 50);
        assert_eq!(first(0., 6.), 56);
        // It never leaves the video.
        assert_eq!(first(0., 400.), 100);
        assert_eq!(first(0., -400.), 0);
        let whole = cropped(&video, 100, 200, 0., 6.);
        assert_eq!(whole.get_pixel(0, 0)[0], 0);
    }

    #[test]
    fn film_artwork_is_added_to_what_lies_under_it() {
        for (from, over_grey) in [([75, 75, 75, 191], 83), ([255, 255, 255, 255], 255)] {
            let mut pixel = Rgba(from);
            brighten(&mut pixel);
            let alpha = f32::from(pixel[3]) / 255.;
            let seen = f32::from(pixel[0]) * alpha + 32. * (1. - alpha);
            assert!((seen - over_grey as f32).abs() <= 1., "{seen}");
        }
        let mut clear = Rgba([9, 9, 9, 0]);
        brighten(&mut clear);
        assert_eq!(clear, Rgba([9, 9, 9, 0]));
    }

    #[test]
    fn the_panes_box_keeps_its_insets_at_every_scale() {
        assert_eq!(pane_box((407, 732), 1.), Some(((385, 724), (18, 4))));
        assert_eq!(pane_box((814, 1465), 2.), Some(((770, 1449), (36, 8))));
        assert_eq!(pane_box((20, 20), 1.), None);
    }

    #[test]
    fn reject_unfamiliar_or_empty_resource() {
        assert!(opening(&RgbaImage::new(32, 32)).is_none());
        assert!(opening(&RgbaImage::from_pixel(32, 32, Rgba([0, 0, 0, 255]))).is_none());
    }

    #[test]
    fn retain_partial_points_and_transparent_edges_at_native_size() {
        let pixel = Rgba([37, 119, 240, 182]);
        let item = RgbaImage::from_pixel(192, 125, pixel);
        let grid = picture(&item, 192, Artwork::Grid, None);
        assert_eq!(grid, item);
        let small = RgbaImage::from_pixel(33, 53, pixel);
        let grid = picture(&small, 192, Artwork::Grid, None);
        assert_eq!(grid.dimensions(), (192, 53));
        assert_eq!(alpha_bounds(&grid), Some((79, 0, 111, 52)));
        assert_eq!(grid.get_pixel(79, 1), &pixel);
        let tile = picture(&small, 192, Artwork::Inline, None);
        assert_eq!(alpha_bounds(&tile), Some((79, 69, 111, 121)));
    }

    #[test]
    fn a_fixed_slot_and_a_fitted_row_match_the_windows_aperture() {
        use windows::Win32::Graphics::Imaging::GUID_WICPixelFormat32bppBGRA;
        use windows::core::Interface;

        let _apartment = crate::shell::Apartment::initialize().unwrap();
        let factory = super::super::imaging_factory().unwrap();
        let mut frames = Frames::default();
        let mut sample = |w, h, artwork| {
            let bytes = vec![255; (w * h * 4) as usize];
            let image = unsafe {
                factory.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppBGRA, w * 4, &bytes)
            }
            .unwrap();
            let frame = frames
                .render_picture(&image.cast().unwrap(), 192, artwork, &factory)
                .unwrap();
            let height = frame.height();
            let pixels = frame.pixels().filter(|p| p[1] == 255).count() as u32;
            (height, pixels)
        };
        // The same 16:10 photo in the slot bitmap and in the full Shell
        // cache. Both retain the baseline and the original shadow.
        assert_eq!(sample(192, 120, Artwork::Grid), (124, 180 * 112));
        assert_eq!(sample(256, 160, Artwork::Fitted), (124, 178 * 112));
        // An odd frame height alone is no reason to resample a picture.
        assert_eq!(sample(256, 144, Artwork::Fitted), (113, 180 * 101));
        assert_eq!(sample(256, 143, Artwork::Fitted), (112, 178 * 100));
        assert_eq!(sample(33, 53, Artwork::Fitted), (65, 33 * 53));
    }

    #[test]
    fn native_frame_preserves_small_translucent_pictures() {
        let _apartment = crate::shell::Apartment::initialize().unwrap();
        let factory = super::super::imaging_factory().unwrap();
        let pixel = Rgba([37, 119, 240, 182]);
        let grid = Frames::default().render(
            RgbaImage::from_pixel(33, 53, pixel),
            192,
            Artwork::Grid,
            false,
            &factory,
        );
        // Two physical pixels per point. The image keeps its odd dimensions
        // inside the four-pixel top and eight-pixel bottom shadow.
        assert_eq!(grid.dimensions(), (192, 65));
        assert_eq!(grid.get_pixel(77, 4), &pixel);
        assert_eq!(grid.get_pixel(109, 56), &pixel);
        assert_eq!(grid.pixels().filter(|&&p| p == pixel).count(), 33 * 53);
    }

    #[test]
    fn native_frames_work_at_intermediate_sizes() {
        use windows::Win32::{
            Graphics::Imaging::CLSID_WICImagingFactory,
            System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        };
        let _apartment = crate::shell::Apartment::initialize().unwrap();
        let factory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .unwrap();
        let mut frames = Frames::default();
        let pixel = Rgba([140, 110, 84, 255]);
        for (edge, inset, extent) in [
            (32, 0, 29),
            (48, 0, 45),
            (64, 2, 58),
            (96, 2, 90),
            (128, 4, 116),
            (192, 4, 180),
            (256, 4, 244),
        ] {
            let icon = frames.render(
                RgbaImage::from_pixel(300, 300, pixel),
                edge,
                Artwork::Caption,
                false,
                &factory,
            );
            assert_eq!(icon.dimensions(), (edge, edge));
            assert_eq!(icon.get_pixel(inset, inset), &pixel);
            assert_eq!(
                icon.pixels().filter(|&&p| p == pixel).count(),
                (extent * extent) as usize
            );
            let film = frames.render(
                RgbaImage::from_pixel(192, 108, pixel),
                edge,
                Artwork::Inline,
                true,
                &factory,
            );
            assert_eq!(film.get_pixel(edge / 2, edge / 2), &pixel);
            assert_ne!(film.get_pixel(edge / 10, edge / 2), &pixel);
        }
    }
}
