//! What stays in view when only the size of the icons changes. File Explorer keeps the line that
//! lies on the edge the list was last scrolled to, by its number: with more items in a line, other
//! items are on it. The pointer and the selection have no part in it. Any other view starts over.
use super::{Flow, FolderView, Handle};

/// A place in a list, counted in its lines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Held {
    /// This many lines, and a share of the next, are over the leading edge.
    Over(f32),
    /// The trailing edge is right behind this many lines.
    Through(usize),
}

impl Handle {
    /// The handle for the same list in another view.
    pub(crate) fn for_view(&self, from: FolderView, to: FolderView) -> Self {
        let sizes = from.spreads() && to.spreads() || from.small() && to.small();
        let held = sizes
            .then(|| {
                let (flow, y) = (self.flow()?, -f32::from(self.scroll.offset().y));
                // A line there was no room for is still held as long as nobody scrolls.
                self.held
                    .filter(|&held| (flow.held_offset(held) - y).abs() < 1.)
                    .or_else(|| flow.held(y))
            })
            .flatten();
        Self {
            held,
            ..Self::default()
        }
    }
}

impl Flow {
    fn held(&self, y: f32) -> Option<Held> {
        if y <= 0. || self.line_count == 0 {
            return None;
        }
        let whole = |lines: f32| {
            let near = lines.round();
            // The list ends short of the gap below its last line.
            ((lines - near).abs() * self.row < self.mode.row_gap() + 0.5).then_some(near)
        };
        let over = self.lines_above(y);
        if let Some(lines) = whole(over) {
            return Some(Held::Over(lines));
        }
        let through = whole(self.lines_above(y + self.viewport.1));
        Some(through.map_or(Held::Over(over), |lines| Held::Through(lines as usize)))
    }

    /// An item on the line held, whose surroundings must be measured before it can be placed.
    pub(super) fn held_item(&self, held: Held) -> Option<usize> {
        let line = match held {
            Held::Over(lines) => lines as usize,
            Held::Through(lines) => lines.saturating_sub(1),
        };
        let mut before = 0;
        for section in self.sections.iter() {
            before += usize::from(section.heading.is_some());
            if line < before + section.lines {
                let line = section.first_line + line.saturating_sub(before);
                return Some(self.on_line(line, 0));
            }
            before += section.lines;
        }
        self.line_count
            .checked_sub(1)
            .map(|line| self.on_line(line, 0))
    }

    /// How far the list is scrolled with this held.
    pub(super) fn held_offset(&self, held: Held) -> f32 {
        let end = (self.height - self.viewport.1).max(0.);
        let place = match held {
            Held::Over(lines) => self.line_edge(lines as usize).map(|from| {
                let to = self.line_edge(lines as usize + 1).unwrap_or(self.height);
                from + (to - from) * lines.fract()
            }),
            Held::Through(lines) => self.line_edge(lines).map(|edge| edge - self.viewport.1),
        };
        let place = (place.unwrap_or(end) / self.pixel).round() * self.pixel;
        place.clamp(0., end)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Metrics, tests::metrics};
    use super::*;

    fn flow(mode: FolderView) -> Flow {
        let measured = Metrics {
            scale: 2.,
            width: 582.,
            height: 732.5,
            ..metrics(mode, 1436)
        };
        Flow::new(measured, &Default::default())
    }

    /// As File Explorer had it at 200% with 1436 files, in columns that change from five to six.
    #[test]
    fn another_icon_size_keeps_the_line_at_the_edge() {
        let (large, smaller) = (flow(FolderView::Large), flow(FolderView::Zoomed(83)));
        assert_eq!((large.columns(), smaller.columns()), (5, 6));
        // Scrolled down with the wheel, a line ends at the lower edge. It still does.
        let y = large.line_edge(42).unwrap() - 732.5;
        assert_eq!(large.held(y), Some(Held::Through(42)));
        let next = smaller.held_offset(Held::Through(42));
        assert_eq!(next + 732.5, smaller.line_edge(42).unwrap());
        assert_eq!(smaller.held(next), Some(Held::Through(42)));
        // Scrolled up, one starts at the upper edge.
        let y = large.line_edge(36).unwrap();
        assert_eq!(large.held(y), Some(Held::Over(36.)));
        assert_eq!(
            smaller.held_offset(Held::Over(36.)),
            smaller.line_edge(36).unwrap()
        );
        assert_eq!(smaller.held_item(Held::Over(36.)), Some(36 * 6));
        // Dragged to anywhere, the same share of a line is above.
        let y = large.line_edge(93).unwrap() + 111.;
        let Some(held @ Held::Over(lines)) = large.held(y) else {
            panic!("no line is at an edge");
        };
        assert!((lines - (93. + 111. / 118.)).abs() < 0.001);
        let next = smaller.held_offset(held) - smaller.line_edge(93).unwrap();
        assert!((next - 105. * 111. / 118.).abs() <= 0.5);
    }

    #[test]
    fn the_start_and_the_end_stay_where_they_are() {
        let (large, smaller) = (flow(FolderView::Large), flow(FolderView::Zoomed(83)));
        assert_eq!(large.held(0.), None);
        let end = large.height - 732.5;
        let held = large.held(end).unwrap();
        assert_eq!(smaller.held_offset(held), smaller.height - 732.5);
        assert_eq!(large.held_offset(held), end);
    }

    /// As File Explorer at 200%, scrolled to the end by the wheel and by the End key alike.
    #[test]
    fn a_grid_ends_with_its_last_row() {
        for mode in [
            FolderView::ExtraLarge,
            FolderView::Large,
            FolderView::Small,
            FolderView::Tiles,
        ] {
            let flow = flow(mode);
            let last = flow.item_box(1435).unwrap();
            assert_eq!(flow.height, last.bottom, "{mode:?}");
            let end = flow.height - flow.viewport.1;
            assert_eq!(flow.reveal(1435, (0., 0.)).1, end);
            assert_eq!(flow.scroll_rows(end - 30., 3, true), end);
        }
    }

    /// File Explorer fits a column to these: 24 whole rows and a part of one at the start.
    #[test]
    fn the_rows_in_view_are_those_drawn() {
        let entries: Vec<_> = (0..40)
            .map(|i| crate::listing::Record::file(format!("{i}").into(), false, None, None, false))
            .collect();
        let measured = Metrics {
            scale: 2.,
            height: 689.5,
            ..metrics(FolderView::Details, 40)
        };
        let handle = Handle::default();
        assert!(handle.in_view().is_empty());
        let captions = super::super::Captions {
            entries: &entries[..],
            extensions: true,
            least_lines: 1,
        };
        let flow = handle.measure(
            measured,
            &Default::default(),
            None,
            None,
            captions,
            |_| vec![],
        );
        assert_eq!(handle.in_view(), (0..25).collect::<Vec<_>>());
        let end = flow.height - flow.viewport.1;
        handle
            .scroll
            .set_offset(gpui::point(gpui::px(0.), gpui::px(-end)));
        assert_eq!(handle.in_view(), (15..40).collect::<Vec<_>>());
    }

    /// File Explorer is back at the end after a turn out and one in, though fewer lines were enough
    /// for the smaller icons.
    #[test]
    fn a_line_that_is_out_of_reach_is_not_forgotten() {
        let entries: Vec<_> = (0..1436)
            .map(|i| {
                crate::listing::Record::file(format!("{i}.txt").into(), false, None, None, false)
            })
            .collect();
        let show = |handle: &Handle, mode| {
            let measured = Metrics {
                scale: 2.,
                width: 582.,
                height: 732.5,
                ..metrics(mode, 1436)
            };
            let captions = super::super::Captions {
                entries: &entries[..],
                extensions: true,
                least_lines: 1,
            };
            let flow = handle.measure(
                measured,
                &Default::default(),
                None,
                None,
                captions,
                |_| vec![],
            );
            (flow.height - 732.5, -f32::from(handle.scroll.offset().y))
        };
        let (large, smaller) = (FolderView::Large, FolderView::Zoomed(83));
        let first = Handle::default();
        let (end, _) = show(&first, large);
        first
            .scroll
            .set_offset(gpui::point(gpui::px(0.), gpui::px(-end)));
        let second = first.for_view(large, smaller);
        let (end, at) = show(&second, smaller);
        assert_eq!(at, end);
        let third = second.for_view(smaller, large);
        let (end, at) = show(&third, large);
        assert_eq!(at, end);
        // Once somebody scrolls, it is the line there that counts.
        second
            .scroll
            .set_offset(gpui::point(gpui::px(0.), gpui::px(-3000.)));
        assert!(show(&second.for_view(smaller, large), large).1 < end / 2.);
    }

    #[test]
    fn another_view_starts_over() {
        let handle = Handle::default();
        for (from, to) in [
            (FolderView::Details, FolderView::Large),
            (FolderView::Large, FolderView::Details),
            (FolderView::Zoomed(33), FolderView::Zoomed(31)),
            (FolderView::Small, FolderView::List),
            (FolderView::Tiles, FolderView::Content),
        ] {
            assert_eq!(handle.for_view(from, to).held, None);
        }
    }
}
