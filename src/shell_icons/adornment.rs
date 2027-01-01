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
