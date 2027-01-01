//! Gallery's virtual list has equal-height rows, but not equal numbers of photos.
//! Partition once per layout change. The keyboard, scrollbar, year ticks and paint
//! all refer to the same boundaries, even as the pane is resized.

use super::{GAP, Layout};
use gpui::{ScrollStrategy, UniformListScrollHandle};
use std::ops::Range;

/// Track the first visible photo or the focused photo through a reflow.
pub(super) struct Anchor {
    pub index: usize,
    distance: f32,
    height: f32,
    follow_cursor: bool,
}

impl Anchor {
    pub fn capture(
        handle: &UniformListScrollHandle,
        pitch: f32,
        cursor: Option<usize>,
        first: impl FnOnce(usize) -> usize,
        row: impl FnOnce(usize) -> usize,
    ) -> Self {
        let state = handle.0.borrow();
        let offset = (-f32::from(state.base_handle.offset().y)).max(0.);
        let height = f32::from(state.base_handle.bounds().size.height);
        if let Some(index) = cursor {
            let distance = row(index) as f32 * pitch - offset;
            if distance + pitch > 0. && distance < height {
                return Self {
                    index,
                    distance: distance.max(0.),
                    height,
                    follow_cursor: true,
                };
            }
        }
        Self {
            index: first((offset / pitch) as usize),
            distance: 0.,
            height,
            follow_cursor: false,
        }
    }

    pub fn restore(
        self,
        handle: &UniformListScrollHandle,
        pitch: f32,
        row: usize,
        shrinking: bool,
    ) {
        if shrinking && self.follow_cursor {
            // GPUI resolves Nearest with the new viewport during prepaint.
            handle.scroll_to_item(row, ScrollStrategy::Nearest);
        } else {
            let max = (self.height / pitch).floor().max(1.) as usize - 1;
            let offset = ((self.distance / pitch).round() as usize).min(max);
            handle.scroll_to_item_strict_with_offset(row, ScrollStrategy::Top, offset);
        }
    }
}

pub(super) const UNKNOWN_ASPECT: f32 = 1.27;

fn ratio(value: f32) -> f32 {
    value.clamp(0.52, 2.45)
}

#[derive(Default)]
pub(super) struct Rows {
    offsets: Vec<usize>,
}

impl Rows {
    pub(super) fn new(count: usize, layout: Layout, aspect: impl Fn(usize) -> f32) -> Self {
        let mut offsets = Vec::with_capacity(count.div_ceil(layout.columns) + 1);

        // Fit the natural widths first, then reserve the gutters. This avoids
        // cutting a portrait row short just because it has more gutters.
        let mut first = 0;
        while first < count {
            offsets.push(first);
            let mut natural = 0.;
            let mut next = first;
            while next < count {
                let width = layout.height * ratio(aspect(next));
                if next > first && natural + width * 0.5 > layout.width {
                    break;
                }
                natural += width;
                next += 1;
            }
            first = next;
        }

        offsets.push(count);
        Self { offsets }
    }

    pub(super) fn len(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }

    pub(super) fn first(&self, row: usize) -> usize {
        self.offsets
            .get(row.min(self.len()))
            .copied()
            .unwrap_or_default()
    }

    pub(super) fn range(&self, row: usize) -> Range<usize> {
        self.first(row)..self.first(row + 1)
    }

    pub(super) fn row(&self, index: usize) -> usize {
        self.offsets
            .partition_point(|&start| start <= index)
            .saturating_sub(1)
            .min(self.len().saturating_sub(1))
    }

    pub(super) fn travel(
        &self,
        key: &str,
        cursor: Option<usize>,
        page: usize,
        aspect: impl Fn(usize) -> f32,
    ) -> Option<usize> {
        let last = self.first(self.len()).checked_sub(1)?;
        let index = cursor.unwrap_or(0).min(last);
        let row = self.row(index);
        let cells = self.range(row);
        match key {
            "home" => return Some(0),
            "end" => return Some(last),
            "up" | "down" | "pageup" | "pagedown" | "left" | "right" if cursor.is_none() => {
                return Some(0);
            }
            "left" => return Some(index.saturating_sub(1).max(cells.start)),
            "right" => return Some((index + 1).min(cells.end - 1)),
            "up" | "down" | "pageup" | "pagedown" => {}
            _ => return None,
        }
        let step = if key.starts_with("page") {
            page.max(1)
        } else {
            1
        };
        let target = if key.ends_with("up") {
            row.saturating_sub(step)
        } else {
            (row + step).min(self.len() - 1)
        };
        if target == row {
            return Some(index);
        }
        // Aim vertically through the current photo, even when the adjacent row
        // contains more portraits or only a few landscape photos.
        let weight = |i| ratio(aspect(i));
        let center = (cells.start..index).map(weight).sum::<f32>() + 0.5 * weight(index);
        let x = center / cells.map(weight).sum::<f32>();
        let next = self.range(target);
        let mut remaining = x * next.clone().map(weight).sum::<f32>();
        for i in next.clone() {
            remaining -= weight(i);
            if remaining <= 0. {
                return Some(i);
            }
        }
        Some(next.end - 1)
    }
}

/// Proportionally divide the viewport, keeping incomplete last rows left-aligned.
pub(super) fn widths(layout: Layout, aspects: impl Iterator<Item = f32>, last: bool) -> Vec<f32> {
    let mut ratios: Vec<_> = aspects.map(ratio).collect();
    let room = (layout.width - GAP * (ratios.len().saturating_sub(1) as f32)).max(1.);
    let mut unit = room / ratios.iter().sum::<f32>().max(0.001);
    if last {
        unit = unit.min(layout.height);
    }
    for width in &mut ratios {
        *width *= unit;
    }
    ratios
}

/// What is free before each picture of a row, and its width, in whole device pixels. Both of its
/// edges are rounded where they fall, so the row always ends where the page does.
pub(super) fn laid_out(widths: &[f32], scale: f32) -> Vec<(f32, f32)> {
    let pixel = |x: f32| (x * scale + 0.001).round();
    let (mut x, mut end) = (0., 0.);
    widths
        .iter()
        .map(|width| {
            let (left, right) = (pixel(x), pixel(x + width));
            let before = left - end;
            end = right;
            x += width + GAP;
            (before / scale, (right - left) / scale)
        })
        .collect()
}
