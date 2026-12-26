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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;
    /// The rows of the navigation pane File Explorer was measured with: Home and Gallery, 14 rows
    /// of Quick access, and seven rows of the tree.
    fn explorer() -> Layout {
        Layout::new((0..23).map(|i| match i {
            0..2 => 0,
            2..16 => 1,
            _ => 2,
        }))
    }

    /// The places of the marked row under a run of keys, below the top of the tree.
    fn run(tree: &Layout, height: f32, from: usize, keys: &[&str]) -> Vec<(usize, f32)> {
        let handle = ScrollHandle::new();
        let mut mark = from;
        tree.reveal_in(&handle, mark, px(height));
        keys.iter()
            .map(|key| {
                mark = tree.step(key, mark, px(height)).unwrap();
                tree.reveal_in(&handle, mark, px(height));
                (mark, f32::from(tree.top(mark) + handle.offset().y))
            })
            .collect()
    }

    #[test]
    fn the_marked_row_moves_as_in_file_explorer() {
        let tree = explorer();
        let places = |height, from, keys: &[&str]| {
            run(&tree, height, from, keys)
                .into_iter()
                .map(|(_, y)| y)
                .collect::<Vec<_>>()
        };
        // Windows of 500 and 520 points leave the pane 332 and 352.
        assert_eq!(
            places(332., 0, &["down"; 12]),
            [
                38., 102., 134., 166., 198., 230., 262., 256., 256., 224., 256., 256.
            ]
        );
        assert_eq!(
            places(352., 0, &["down"; 12]),
            [
                38., 102., 134., 166., 198., 230., 262., 294., 288., 288., 256., 288.
            ]
        );
        let up = places(332., 21, &["up"; 21]);
        assert_eq!(up[..8], [224., 192., 160., 128., 96., 32., 0., 0.]);
        assert_eq!(up[17..], [0., 32., 0., 6.]);
        assert_eq!(
            run(
                &tree,
                332.,
                0,
                &[
                    "pagedown", "pagedown", "pagedown", "pageup", "pageup", "pageup"
                ]
            ),
            [
                (7, 262.),
                (15, 256.),
                (22, 256.),
                (15, 0.),
                (7, 0.),
                (0, 6.)
            ]
        );
        assert_eq!(
            run(
                &tree,
                352.,
                0,
                &[
                    "pagedown", "pagedown", "pagedown", "pageup", "pageup", "pageup"
                ]
            ),
            [
                (8, 294.),
                (16, 288.),
                (22, 288.),
                (14, 0.),
                (5, 0.),
                (0, 6.)
            ]
        );
    }

    #[test]
    fn a_drag_is_on_a_row_or_between_two_as_in_file_explorer() {
        let tree = explorer();
        // The first two rows, then the first pin, which has a separator above it.
        let at = |row: usize, y: f32| tree.spot(tree.top(row) + px(y), |index| index < 20);
        for (row, y, spot, line) in [
            (0, 2., Spot::Above(0), 6.),
            (0, 16., Spot::On(0), 0.),
            (0, 30., Spot::Below(0), 38.),
            (1, 30., Spot::Below(1), 70.),
            (1, 40., Spot::Above(2), 70.),
            (1, 56., Spot::Above(2), 70.),
            (2, 2., Spot::Above(2), 70.),
            (4, 7.5, Spot::Above(4), 166.),
            (4, 8., Spot::On(4), 0.),
            (4, 24., Spot::On(4), 0.),
            (4, 25., Spot::Below(4), 198.),
            // Inside a branch, all of a row is the row.
            (20, 3., Spot::On(20), 0.),
        ] {
            assert_eq!(at(row, y), Some(spot), "{y} into row {row}");
            assert_eq!(tree.line(spot).map_or(0., f32::from), line);
        }
        assert_eq!(tree.spot(px(3.), |_| true), None);
        assert_eq!(tree.spot(tree.height() + px(TOP + 1.), |_| true), None);
    }

    #[test]
    fn a_view_never_begins_between_a_separator_and_its_row() {
        let tree = explorer();
        let steps = |from, by: isize| {
            std::iter::successors(Some(from), |&first| Some(tree.advance(first, by)))
                .skip(1)
                .take(6)
                .collect::<Vec<_>>()
        };
        assert_eq!(steps(0, 1), [1, 2, 4, 5, 6, 7]);
        assert_eq!(steps(5, -1), [4, 2, 1, 0, 0, 0]);
        // A notch of the wheel.
        assert_eq!(steps(0, 3), [4, 7, 10, 13, 16, 19]);
        assert_eq!(steps(16, -3), [13, 10, 7, 4, 1, 0]);
    }

    #[test]
    fn resizing_can_follow_the_last_painted_slot_without_reversing_a_scroll() {
        let tree = Layout::new((0..24).map(|i| {
            if i < 2 {
                0
            } else if i < 16 {
                1
            } else {
                2
            }
        }));
        let height = px(768.);
        let drive = 20;
        assert!(tree.intersects(drive, px(0.), height));
        assert!(tree.intersects(drive, px(0.), px(723.)));
        assert!(!tree.intersects(drive, px(0.), px(610.)));
        assert!(!tree.intersects(0, px(-70.), height));
        assert!(!tree.intersects(24, px(-70.), height));
        let handle = ScrollHandle::new();
        tree.reveal_in(&handle, drive, px(732.5));
        assert_eq!(handle.offset().y, px(-70.));
        // It is whole in the row the tree keeps clear, and still moves out of it.
        handle.set_offset(point(px(0.), px(-38.)));
        tree.reveal_in(&handle, drive, px(732.5));
        assert_eq!(handle.offset().y, px(-70.));
        tree.reveal_in(&handle, drive, px(371.));
        let top = tree.top(drive) + handle.offset().y;
        assert!(top >= px(0.) && top + px(HEIGHT) <= px(371.));
    }
    #[test]
    fn partial_rows_skip_rules_and_round_trip() {
        let tree = Layout::new([0, 0, 1, 2, 2].into_iter());
        assert_eq!(tree.height(), px(224.));
        assert_eq!(tree.item(2), None);
        assert_eq!(tree.item(4), None);
        for i in 0..5 {
            assert_eq!(tree.item(tree.slot(i)), Some(i));
        }
        let clip = Bounds::new(point(px(0.), px(61.)), size(px(111.), px(44.)));
        assert_eq!(
            tree.visible(clip)
                .filter_map(|i| tree.item(i))
                .collect::<Vec<_>>(),
            [1, 2]
        );
        // Separators count towards a page.
        assert_eq!(tree.step("pageup", 2, px(128.)), Some(1));
        assert_eq!(tree.step("pagedown", 2, px(128.)), Some(3));
    }

    #[test]
    fn expansion_shows_children_without_displacing_their_parent_or_following_a_stale_request() {
        let layout = Layout::new((0..100).map(|_| 0));
        let top = layout.top(8);
        assert_eq!(layout.branch_scroll(8, 12, top, px(200.)), top);
        assert_eq!(layout.branch_scroll(8, 12, top - px(100.), px(200.)), top);
        assert_eq!(layout.branch_scroll(8, 89, top - px(100.), px(200.)), top);
        assert_eq!(
            layout.branch_scroll(8, 89, top + px(80.), px(200.)),
            top + px(80.)
        );
    }

    #[test]
    fn tree_range_uses_the_whole_rows_and_skips_separator_slots() {
        let layout = Layout::new((0..23).map(|i| {
            if i < 2 {
                0
            } else if i < 16 {
                1
            } else {
                2
            }
        }));
        let r = layout.range(px(732.5));
        assert_eq!((r.count, r.page, r.last()), (25, 21, 4));
        assert_eq!(layout.range(px(447.)).page, 12);
        assert_eq!(layout.range(px(448.)).page, 13);
        assert_eq!(r.offset(2), 70.);
        assert_eq!(r.offset(5), 134.);
        for i in 0..=r.last() {
            assert_eq!(r.first(r.offset(i)), i);
        }
    }

    #[test]
    fn deep_scroll_does_not_materialize_offscreen_rows() {
        let tree = Layout::new((0..100_000).map(|i| i.min(2)));
        let clip = Bounds::new(point(px(0.), px(2_000_000.)), size(px(280.), px(670.)));
        assert_eq!(tree.visible(clip).len(), 21);
        assert_eq!(tree.item(tree.visible(clip).start), Some(62_498));
    }
}
