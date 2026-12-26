//! Save the two real crops and a difference image together. No rescaling,
//! alignment search or masking is applied here. Tests with a tolerance for
//! movement should still make that movement visible to a reviewer.

use super::{Menu, NOTICEABLE, channel_difference, output};
use image::{Rgb, RgbImage};
use std::{fs, path::Path};

// The references for these panes are static and have no clocks, hover
// animation or caret. A clipped letter can be just one saturated pixel.
// A missing divider or covered focus edge can be much less conspicuous.
const SUBTLE: u8 = 5;
// A misplaced stroke can be horizontal, vertical or spread along the
// outline of an icon. Count the same number of changed pixels in any
// square of this width, without anchoring the squares to a grid.
const SPAN: u32 = 64;

fn cluster(
    original: &RgbImage,
    candidate: &RgbImage,
    [left, top, width, height]: [u32; 4],
) -> Option<(u32, u32)> {
    // Only panes with enough differences take this pass. Keep the last
    // SPAN rows per column and slide a horizontal sum across each band.
    let changed =
        |x, y| u32::from(channel_difference(original[(x, y)], candidate[(x, y)]) > SUBTLE);
    let mut columns = vec![0u32; width as usize];
    for row in 0..height {
        let y = top + row;
        let mut count = 0;
        for col in 0..width as usize {
            let x = left + col as u32;
            columns[col] += changed(x, y);
            if row >= SPAN {
                columns[col] -= changed(x, y - SPAN);
            }
            count += columns[col];
            if col >= SPAN as usize {
                count -= columns[col - SPAN as usize];
            }
            if count >= SPAN {
                return Some((x, y));
            }
        }
    }
    None
}

fn compare_static(
    original: &RgbImage,
    candidate: &RgbImage,
    [left, top, width, height]: [u32; 4],
) -> Result<[u32; 4], String> {
    assert_eq!(original.dimensions(), candidate.dimensions());
    let mut counts = [0; 4];
    let mut worst = (0, 0, 0);
    for y in top..top + height {
        for x in left..left + width {
            let d = channel_difference(original[(x, y)], candidate[(x, y)]);
            if d > worst.0 {
                worst = (d, x, y);
            }
            for (total, threshold) in counts.iter_mut().zip([0, 2, SUBTLE, NOTICEABLE]) {
                *total += u32::from(d > threshold);
            }
        }
    }
    let (peak, x, y) = worst;
    if counts[3] != 0 {
        Err(format!(
            "{} pixels over {NOTICEABLE} levels, peak {peak} at ({x}, {y})",
            counts[3]
        ))
    } else if counts[2] >= SPAN
        && let Some((x, y)) = cluster(original, candidate, [left, top, width, height])
    {
        Err(format!(
            "{SPAN} pixels over {SUBTLE} levels in a {SPAN} × {SPAN} region ending at ({x}, {y})"
        ))
    } else {
        Ok(counts)
    }
}

pub(super) const PANE: [u32; 4] = [774, 270, 2000, 1470];

pub(super) fn compare_pane(
    original: &RgbImage,
    candidate: &RgbImage,
    name: &str,
    failures: &mut Vec<String>,
) {
    match compare_static(original, candidate, PANE) {
        Ok([any, fine, subtle, strong]) => print!(
            "{name} {strong} pixels over {NOTICEABLE} levels, {subtle} over {SUBTLE}, {fine} over 2, {any} total"
        ),
        Err(issue) => {
            print!("{name} {issue}");
            failures.push(format!("{name}: {issue}"));
        }
    }
}

#[test]
fn static_panes_detect_a_clipped_glyph_and_faint_dividers_in_both_directions() {
    let pane = [1, 1, SPAN, SPAN];
    let a = RgbImage::from_pixel(SPAN + 1, SPAN + 1, Rgb([25; 3]));
    let mut b = a.clone();
    b[(0, 0)] = Rgb([255; 3]); // outside the pane
    b[(1, 1)] = Rgb([26, 25, 25]);
    b[(2, 1)] = Rgb([25, 28, 25]);
    b[(3, 1)] = Rgb([25, 25, 55]);
    assert_eq!(compare_static(&a, &b, pane).unwrap(), [3, 2, 1, 0]);
    b[(3, 1)] = Rgb([25, 25, 56]);
    assert!(compare_static(&a, &b, pane).unwrap_err().contains("(3, 1)"));

    for horizontal in [true, false] {
        let mut b = a.clone();
        let at = |i| if horizontal { (i, SPAN) } else { (SPAN, i) };
        for i in 1..=SPAN {
            b[at(i)] = Rgb([31; 3]);
        }
        assert!(compare_static(&a, &b, pane).is_err());
        b[at(SPAN / 2)] = Rgb([30; 3]);
        assert!(compare_static(&a, &b, pane).is_ok());
    }
}

#[test]
fn a_soft_icon_edge_can_cross_a_tile_boundary_without_a_continuous_line() {
    let side = SPAN * 2;
    let a = RgbImage::from_pixel(side, side, Rgb([25; 3]));
    let mut b = a.clone();
    let pane = [2, 2, side - 2, side - 2];
    // A sparse 8 by 8 pattern straddling both axes of an aligned grid.
    for x in 0..8 {
        for y in 0..8 {
            b[(36 + 8 * x, 36 + 8 * y)] = Rgb([25, 31, 25]);
        }
    }
    assert!(compare_static(&a, &b, pane).unwrap_err().contains("region"));
    b[(36, 36)] = Rgb([25, 30, 25]);
    // Isolated antialiasing elsewhere must not count towards this group.
    b[(2, 2)] = Rgb([25, 31, 25]);
    b[(side - 1, side - 1)] = Rgb([25, 31, 25]);
    assert_eq!(compare_static(&a, &b, pane).unwrap(), [66, 66, 65, 0]);
}

pub(super) fn menus(
    dir: &Path,
    name: &str,
    (original, a): (&RgbImage, Menu),
    (candidate, b): (&RgbImage, Menu),
) {
    save(
        dir,
        name,
        (original, [a.left, a.top, a.width, a.height]),
        (candidate, [b.left, b.top, b.width, b.height]),
    );
}

pub(super) fn region(
    dir: &Path,
    name: &str,
    original: &RgbImage,
    candidate: &RgbImage,
    area: [u32; 4],
) {
    save(dir, name, (original, area), (candidate, area));
}

type Crop<'a> = (&'a RgbImage, [u32; 4]);

fn pixel((image, [left, top, w, h]): Crop<'_>, x: u32, y: u32) -> Option<Rgb<u8>> {
    if x >= w || y >= h {
        return None;
    }
    image.get_pixel_checked(left + x, top + y).copied()
}

fn triptych(a: Crop<'_>, b: Crop<'_>) -> RgbImage {
    const GAP: u32 = 8;
    const BACKGROUND: Rgb<u8> = Rgb([16, 20, 24]);
    let width = a.1[2].max(b.1[2]);
    let height = a.1[3].max(b.1[3]);
    let pitch = width + GAP;
    let mut sheet = RgbImage::from_pixel(pitch * 2 + width, height, BACKGROUND);
    for y in 0..height {
        for x in 0..width {
            let left = pixel(a, x, y);
            let right = pixel(b, x, y);
            let mark = match (left, right) {
                (Some(l), Some(r)) => match channel_difference(l, r) {
                    d if d > NOTICEABLE => Rgb([255, 183, 64]),
                    d if d > SUBTLE => Rgb([189, 128, 255]),
                    _ => Rgb([r[1] / 3; 3]),
                },
                (Some(_), None) => Rgb([255, 110, 140]),
                (None, Some(_)) => Rgb([90, 218, 241]),
                (None, None) => BACKGROUND,
            };
            sheet.put_pixel(x, y, left.unwrap_or(BACKGROUND));
            sheet.put_pixel(pitch + x, y, right.unwrap_or(BACKGROUND));
            sheet.put_pixel(pitch * 2 + x, y, mark);
        }
    }
    sheet
}

pub(super) fn save(dir: &Path, name: &str, a: Crop<'_>, b: Crop<'_>) {
    // An arbitrary replay path is read-only. Never write into the Explorer
    // reference, even if it was accidentally selected for replay.
    if dir.parent() != Some(output().as_path())
        || !dir
            .file_name()
            .is_some_and(|s| s.to_string_lossy().starts_with("accept-"))
    {
        return;
    }
    let root = dir.join("review");
    fs::create_dir_all(&root).expect("create comparison output");
    let path = root.join(format!("{}.png", name.replace('/', "-")));
    triptych(a, b)
        .save(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
}

#[test]
fn comparison_keeps_original_pixels_and_exposes_missing_rows() {
    let a = RgbImage::from_pixel(3, 3, Rgb([40; 3]));
    let mut b = a.clone();
    b.put_pixel(1, 1, Rgb([100, 40, 40]));
    b.put_pixel(1, 2, Rgb([40, 46, 40]));
    let image = triptych((&a, [0, 1, 2, 2]), (&b, [1, 1, 1, 3]));
    assert_eq!(image.dimensions(), (22, 3));
    assert_eq!(image[(0, 0)], a[(0, 1)]);
    assert_eq!(image[(10, 0)], b[(1, 1)]);
    assert_eq!(image[(20, 0)], Rgb([255, 183, 64]));
    assert_eq!(image[(20, 1)], Rgb([189, 128, 255]));
    assert_eq!(image[(21, 1)], Rgb([255, 110, 140]));
    assert_eq!(image[(20, 2)], Rgb([16, 20, 24]));
}
