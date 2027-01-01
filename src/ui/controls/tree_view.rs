//! Indexed tree layout. A separator occupies a slot without consuming an item, a keyboard stop or
//! a focus handle. It belongs to the row below it: the native tree makes that row twice as high,
//! and never begins its view between the two.
use gpui::{Bounds, Pixels, ScrollHandle, point, px};
use std::ops::Range;

pub(crate) const HEIGHT: f32 = 32.;
pub(crate) const TOP: f32 = 6.;

#[path = "tree_view/row.rs"]
pub(crate) mod row;

/// What a point of a tree is on: a row, or the gap above or below one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Spot {
    On(usize),
    Above(usize),
    Below(usize),
}

/// How much of a row at either end stands for the gap there.
const GAP: f32 = 0.25;

#[derive(Default)]
pub(crate) struct Layout {
    count: usize,
    separators: Vec<usize>,
}
impl Layout {
    pub(crate) fn new<T: Eq>(sections: impl Iterator<Item = T>) -> Self {
        let mut layout = Self::default();
        let mut previous = None;
        for section in sections {
            if previous.as_ref().is_some_and(|prev| prev != &section) {
                layout
                    .separators
                    .push(layout.count + layout.separators.len());
            }
            previous = Some(section);
            layout.count += 1;
        }
        layout
    }
    pub(crate) fn height(&self) -> Pixels {
        px(HEIGHT * (self.count + self.separators.len()) as f32)
    }
    pub(crate) fn visible(&self, clip: Bounds<Pixels>) -> Range<usize> {
        let start = (f32::from(clip.top()) / HEIGHT).floor() as usize;
        let end = (f32::from(clip.bottom()) / HEIGHT).ceil() as usize;
        start..end.min(self.count + self.separators.len())
    }
    pub(crate) fn item(&self, slot: usize) -> Option<usize> {
        let preceding = self.separators.binary_search(&slot).err()?;
        let index = slot.checked_sub(preceding)?;
        (index < self.count).then_some(index)
    }
    fn slot(&self, index: usize) -> usize {
        let mut position = index;
        for &rule in &self.separators {
            if rule > position {
                break;
            }
            position += 1;
        }
        position
    }
    pub(crate) fn top(&self, index: usize) -> Pixels {
        px(TOP + self.slot(index) as f32 * HEIGHT)
    }
    pub(crate) fn range(&self, height: Pixels) -> crate::scrollbar::Rows {
        // Native tree views reserve one row for partially visible edges.
        // Separators occupy a scroll position but are never keyboard stops.
        let visible = (f32::from(height) / HEIGHT).floor() as usize;
        crate::scrollbar::Rows {
            leading: TOP,
            stride: HEIGHT,
            count: self.count + self.separators.len(),
            page: visible.saturating_sub(1).max(1),
        }
    }

    /// A height in the window as one from the top of the tree.
    pub(crate) fn from_top(handle: &ScrollHandle, y: Pixels) -> Pixels {
        y - handle.bounds().top() - handle.offset().y
    }

    /// What is at a height from the top of the tree. Only rows that things can be put between
    /// have a gap at each end. A separator is part of the gap above its row.
    pub(crate) fn spot(&self, y: Pixels, parted: impl Fn(usize) -> bool) -> Option<Spot> {
        let y = (f32::from(y) - TOP) / HEIGHT;
        if y < 0. {
            return None;
        }
        let slot = y as usize;
        let Some(index) = self.item(slot) else {
            return self.item(slot + 1).map(Spot::Above);
        };
        let part = y.fract();
        Some(if !parted(index) {
            Spot::On(index)
        } else if part < GAP {
            Spot::Above(index)
        } else if part > 1. - GAP {
            Spot::Below(index)
        } else {
            Spot::On(index)
        })
    }

    /// How far from the top of the tree the line between two rows is drawn.
    pub(crate) fn line(&self, spot: Spot) -> Option<Pixels> {
        match spot {
            Spot::On(_) => None,
            Spot::Above(index) => Some(px(TOP + self.start(index) as f32 * HEIGHT)),
            Spot::Below(index) => Some(self.top(index) + px(HEIGHT)),
        }
    }

    /// The first slot of a row, which is that of the separator above it if it has one.
    fn start(&self, index: usize) -> usize {
        let slot = self.slot(index);
        slot - usize::from(self.divided(slot))
    }

    fn divided(&self, slot: usize) -> bool {
        slot > 0 && self.separators.binary_search(&(slot - 1)).is_ok()
    }

    /// The slot a view can begin at, going on in the direction it came from.
    fn settle(&self, first: usize, back: bool) -> usize {
        match (self.divided(first), back) {
            (false, _) => first,
            (true, true) => first - 1,
            (true, false) => first + 1,
        }
    }

    pub(crate) fn advance(&self, first: usize, amount: isize) -> usize {
        let last = (self.count + self.separators.len()).saturating_sub(1);
        self.settle(first.saturating_add_signed(amount).min(last), amount < 0)
    }

    pub(crate) fn scroll(&self, handle: &ScrollHandle, lines: isize) {
        let range = self.range(handle.bounds().size.height);
        let first = range.first(-f32::from(handle.offset().y));
        let next = range.offset(self.advance(first, lines));
        handle.set_offset(point(px(0.), px(-next)));
    }

    pub(crate) fn reveal(&self, handle: &ScrollHandle, index: usize) {
        self.reveal_in(handle, index, handle.bounds().size.height)
    }
    pub(crate) fn in_view(&self, handle: &ScrollHandle, index: usize) -> bool {
        let height = handle.bounds().size.height;
        self.intersects(index, handle.offset().y, height)
    }

    // A tree's page step deliberately reserves one slot. It is not the
    // visible rectangle: a destination in that last slot can still be fully
    // painted and must stay visible when the window gets shorter.
    fn intersects(&self, index: usize, offset: Pixels, height: Pixels) -> bool {
        if height <= px(0.) || index >= self.count {
            return false;
        }
        let top = self.top(index) + offset;
        top < height && top + px(HEIGHT) > px(0.)
    }
    /// Brings a row into view as the native tree does, which keeps one more row clear below it.
    pub(crate) fn reveal_in(&self, handle: &ScrollHandle, index: usize, height: Pixels) {
        if height <= px(0.) || index >= self.count {
            return;
        }
        let range = self.range(height);
        let first = range.first(-f32::from(handle.offset().y));
        let next = self.first_showing(index, first, range.page);
        if next != first {
            handle.set_offset(point(px(0.), px(-range.offset(next))));
        }
    }

    fn first_showing(&self, index: usize, first: usize, page: usize) -> usize {
        let (start, end) = (self.start(index), self.slot(index) + 1);
        if start < first {
            start
        } else if end > first + page {
            self.settle(end - page, false)
        } else {
            first
        }
    }

    fn branch_scroll(&self, start: usize, end: usize, visible: Pixels, height: Pixels) -> Pixels {
        let parent = self.top(start);
        if height <= px(0.) || parent + px(HEIGHT) <= visible || parent >= visible + height {
            return visible;
        }
        let range = self.range(height);
        let needed = (self.slot(end) + 1).saturating_sub(range.page);
        let first = range.first(visible.into());
        let next = self.settle(needed.max(first), false);
        px(range.offset(self.start(start).min(next)))
    }

    pub(crate) fn reveal_branch(&self, handle: &ScrollHandle, start: usize, end: usize) {
        let visible = -handle.offset().y;
        let next = self.branch_scroll(start, end, visible, handle.bounds().size.height);
        if next != visible {
            handle.set_offset(point(px(0.), -next));
        }
    }
    pub(crate) fn step(&self, key: &str, index: usize, height: Pixels) -> Option<usize> {
        let last = self.count.checked_sub(1)?;
        let jump = self.range(height).jump() as isize;
        // A page is so many slots. One with a separator belongs to the row below.
        let page = |by: isize| {
            let slot = self.slot(index).saturating_add_signed(by);
            self.item(slot)
                .or_else(|| self.item(slot + 1))
                .unwrap_or(last)
        };
        Some(match key {
            "home" => 0,
            "end" => last,
            "pageup" => page(-jump),
            "pagedown" => page(jump),
            "down" => (index + 1).min(last),
            "up" => index.saturating_sub(1),
            _ => return None,
        })
    }
}
