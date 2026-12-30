//! File Explorer's scroll bar counts lines rather than points: rows of items, and the heading of
//! each group. What it shows to be in view is what fits in the first page. Once the last line has
//! been there it is what fits in the last page, until the folder is laid out again.
use super::{Flow, FolderView, Handle, Section};
use crate::scrollbar::Counted;

impl Flow {
    fn total_lines(&self) -> f32 {
        if self.list() {
            // A heading is above its columns.
            return self.line_count as f32;
        }
        let headings = self.sections.iter().filter(|s| s.heading.is_some()).count();
        (self.line_count + headings) as f32
    }

    /// Where the first line of a section starts.
    fn section_top(&self, section: &Section) -> f32 {
        section
            .heading
            .map_or_else(|| self.line_start(section, 0), |heading| heading.top)
    }

    /// How many lines there are above this place, with the share of the one that it cuts.
    pub(super) fn lines_above(&self, y: f32) -> f32 {
        // Half of the space between two rows of Details belongs to each. For a click more of it
        // belongs to the lower one.
        let y = y - f32::from(u8::from(self.mode == FolderView::Details));
        let next = self.sections.partition_point(|s| self.section_top(s) <= y);
        let Some((index, section)) = next
            .checked_sub(1)
            .and_then(|index| Some((index, self.sections.get(index)?)))
        else {
            return 0.;
        };
        let share = |from: f32, to: f32| ((y - from) / (to - from).max(1.)).clamp(0., 1.);
        let mut above = section.first_line as f32;
        if let Some(heading) = section.heading {
            above += index as f32 + share(heading.top, self.line_start(section, 0));
        }
        if section.lines == 0 || y <= self.line_start(section, 0) {
            return above;
        }
        let line = self.line_at(section, y).min(section.lines - 1);
        let (from, to) = (
            self.line_start(section, line),
            self.line_start(section, line + 1),
        );
        above + line as f32 + share(from, to)
    }

    /// Where this line starts, counting headings.
    pub(super) fn line_edge(&self, line: usize) -> Option<f32> {
        let mut before = 0;
        for section in self.sections.iter() {
            let heading = usize::from(section.heading.is_some());
            if line < before + heading {
                return Some(self.section_top(section));
            }
            before += heading;
            if line < before + section.lines {
                return Some(self.line_start(section, line - before));
            }
            before += section.lines;
        }
        None
    }

    /// How many lines fit in a page, at the start of the list or at its end.
    fn page_lines(&self, page: f32, reach: f32, ended: bool) -> f32 {
        if self.list() {
            // Its last column can go all the way to the leading edge.
            return 1.;
        }
        let lines = if ended {
            self.total_lines() - self.lines_above(reach - self.mode.row_gap())
        } else {
            self.lines_above(page - self.pixel)
        };
        // It counts in hundredths.
        (lines * 100.).floor() / 100.
    }

    /// The lines that have gone out of view at the start. At the end a page of them is left.
    fn lines_gone(&self, from: f32, reach: f32) -> f32 {
        if self.list() {
            let line = self.visual_line(from + 0.01).min(self.line_count - 1);
            let start = self.column_offset(line);
            let next = self.column_offset((line + 1).min(self.line_count - 1));
            return line as f32 + ((from - start) / (next - start).max(1.)).clamp(0., 1.);
        }
        self.lines_above(from - self.mode.row_gap() * from / reach)
    }

    fn share(&self, page: f32, from: f32, reach: f32, ended: bool) -> (f32, f32) {
        let total = self.total_lines();
        let shown = self.page_lines(page, reach, ended);
        let along = self.lines_gone(from, reach) / (total - shown).max(0.01);
        (shown / (total - 0.01), along.clamp(0., 1.))
    }

    /// The other way round: where the list is once it has gone this far along.
    fn offset_at(&self, page: f32, reach: f32, along: f32, ended: bool) -> f32 {
        if self.list() {
            // Only whole columns. The next one comes when two thirds of this one have gone.
            let gone = along * (self.line_count - 1) as f32 + 1. / 3.;
            return self.column_offset((gone as usize).min(self.line_count - 1));
        }
        if along >= self.share(page, reach, reach, ended).1 {
            return reach;
        }
        let (mut low, mut high) = (0., reach);
        for _ in 0..32 {
            let middle = (low + high) / 2.;
            if self.share(page, middle, reach, ended).1 < along {
                low = middle;
            } else {
                high = middle;
            }
        }
        high
    }

    /// Where a click beside the grip leads: as many whole lines on as there are in view.
    fn page_on(&self, page: f32, from: f32, reach: f32, forward: bool) -> f32 {
        if self.list() {
            let last = self.line_count - 1;
            let line = self.visual_line(from + 0.01).min(last);
            let start = self.column_offset(line);
            let whole = (line..=last)
                .take_while(|&line| self.span(line).1 <= start + page)
                .count()
                .max(1);
            let to = if forward {
                line + whole
            } else {
                line.saturating_sub(whole)
            };
            return self.column_offset(to.min(last));
        }
        // The edge of a row is where an arrow leaves it as well.
        let edge = self.row_offset;
        let first = (self.lines_above(from - edge) - 0.05).ceil().max(0.);
        let whole = (self.lines_above(from + page) - first).floor().max(1.);
        if forward {
            let to = self.line_edge((first + whole) as usize);
            to.map_or(reach, |to| (to + edge).min(reach))
        } else if whole >= first {
            0.
        } else {
            let to = self.line_edge((first - whole) as usize);
            to.map_or(0., |to| to + edge)
        }
    }
}

/// The scroll bar under List.
impl Counted for Flow {
    fn step(&self, from: f32, forward: bool) -> f32 {
        self.column_step(from, forward)
    }

    fn turn(&self, page: f32, from: f32, reach: f32, forward: bool) -> f32 {
        self.page_on(page, from, reach, forward)
    }

    fn measure(&self, page: f32, from: f32, reach: f32) -> (f32, f32) {
        // A single column is as wide as it is.
        if self.line_count < 2 {
            return (page / (page + reach), from / reach);
        }
        self.share(page, from, reach, false)
    }

    fn place(&self, page: f32, reach: f32, along: f32) -> f32 {
        if self.line_count < 2 {
            return along * reach;
        }
        self.offset_at(page, reach, along, false)
    }
}

/// The scroll bar beside all the other layouts.
impl Counted for Handle {
    fn step(&self, from: f32, forward: bool) -> f32 {
        self.arrow(from, forward)
    }

    fn turn(&self, page: f32, from: f32, reach: f32, forward: bool) -> f32 {
        let state = self.current.borrow();
        state.as_ref().map_or(from, |last| {
            let flow = &last.flow;
            flow.page_on(page, from, reach, forward)
        })
    }

    fn measure(&self, page: f32, from: f32, reach: f32) -> (f32, f32) {
        let mut state = self.current.borrow_mut();
        let Some(last) = state.as_mut() else {
            return (page / (page + reach), from / reach);
        };
        last.ended |= last.flow.lines_above(from + page) > last.flow.total_lines() - 1.;
        last.flow.share(page, from, reach, last.ended)
    }

    fn place(&self, page: f32, reach: f32, along: f32) -> f32 {
        let state = self.current.borrow();
        state.as_ref().map_or(along * reach, |last| {
            last.flow.offset_at(page, reach, along, last.ended)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Metrics, tests::metrics};
    use super::*;
    use crate::listing::groups::{Group, Grouping};

    fn flow(mode: FolderView, height: f32, groups: &Grouping) -> Flow {
        let measured = Metrics {
            scale: 2.,
            width: 582.,
            height,
            ..metrics(mode, 100)
        };
        Flow::new(measured, groups)
    }

    /// As File Explorer counts at 200%, first and once its end has been seen.
    #[test]
    fn a_scroll_bar_counts_the_lines_in_a_page() {
        for (mode, page, lines, first, ended) in [
            (FolderView::Details, 689.5, 100., 24.46, 24.69),
            (FolderView::Details, 489.5, 100., 17.32, 17.55),
            (FolderView::Details, 409.5, 100., 14.46, 14.69),
            (FolderView::ExtraLarge, 732.5, 25., 4.84, 4.88),
            (FolderView::ExtraLarge, 452.5, 25., 2.97, 3.02),
            (FolderView::Large, 732.5, 20., 6.15, 6.21),
            (FolderView::Large, 622.5, 20., 5.22, 5.28),
            (FolderView::Medium, 732.5, 15., 10.37, 10.47),
            (FolderView::Medium, 452.5, 15., 6.37, 6.47),
            (FolderView::Content, 732.5, 100., 14.80, 14.92),
            (FolderView::Content, 622.5, 100., 12.56, 12.68),
        ] {
            let flow = flow(mode, page, &Grouping::default());
            assert_eq!(flow.total_lines(), lines, "{mode:?}");
            for (expected, ended) in [(first, false), (ended, true)] {
                let counted = flow.page_lines(page, flow.height - page, ended);
                assert!(
                    (counted - expected).abs() < 0.025,
                    "{mode:?} {page}: {counted}, not {expected}"
                );
            }
        }
    }

    #[test]
    fn a_page_is_the_lines_that_fit_and_ends_on_an_edge() {
        for (mode, page, first, then) in [
            (FolderView::Details, 689.5, 24, 24),
            // The space over the first row leaves room for one less.
            (FolderView::Large, 709., 5, 6),
            (FolderView::Content, 732.5, 14, 14),
        ] {
            let flow = flow(mode, page, &Grouping::default());
            let reach = flow.height - page;
            let edge = |line| flow.line_edge(line).unwrap() + flow.row_offset;
            let one = flow.page_on(page, 0., reach, true);
            assert_eq!(one, edge(first), "{mode:?}");
            let two = flow.page_on(page, one, reach, true);
            assert_eq!(two, edge(first + then).min(reach), "{mode:?}");
            if two < reach {
                assert_eq!(flow.page_on(page, two, reach, false), one, "{mode:?}");
            }
            assert_eq!(flow.page_on(page, one, reach, false), 0., "{mode:?}");
            assert_eq!(flow.page_on(page, reach - 5., reach, true), reach);
        }
    }

    /// As File Explorer did with 300 files in columns 155 points apart and 587 points of room.
    #[test]
    fn list_counts_columns_and_stays_on_them() {
        let measured = Metrics {
            row_width: 145.,
            width: 587.,
            height: 713.,
            ..metrics(FolderView::List, 300)
        };
        let flow = Flow::new(measured, &Grouping::default());
        let columns = flow.line_count as f32;
        let (page, reach) = (587., flow.width - 587.);
        let at = |from| flow.share(page, from, reach, false);
        assert_eq!(at(0.), (1. / (columns - 0.01), 0.));
        assert_eq!(at(reach).1, 1.);
        let third = flow.page_on(page, 0., reach, true);
        assert_eq!(third, flow.column_offset(3));
        assert!((at(third).1 - 3. / (columns - 1.)).abs() < 0.001);
        assert_eq!(flow.page_on(page, third, reach, false), 0.);
        for (gone, column) in [(4.2, 4), (4.48, 4), (4.76, 5), (5.6, 5), (columns - 1., 0)] {
            let to = flow.offset_at(page, reach, gone / (columns - 1.), false);
            let column = if column == 0 {
                flow.line_count - 1
            } else {
                column
            };
            assert_eq!(to, flow.column_offset(column), "{gone}");
        }
    }

    #[test]
    fn a_heading_is_a_line_and_a_drag_finds_the_place_again() {
        let groups = Grouping {
            groups: [("a", 0..67), ("b", 67..100)]
                .map(|(label, items)| Group {
                    label: label.into(),
                    items,
                })
                .into_iter()
                .collect(),
            ..Default::default()
        };
        for (mode, lines, first) in [
            (FolderView::Medium, 17., 11.),
            (FolderView::Large, 23., 6.94),
            (FolderView::Content, 102., 15.32),
        ] {
            let page = 732.5;
            let flow = flow(mode, page, &groups);
            let reach = flow.height - page;
            assert_eq!(flow.total_lines(), lines, "{mode:?}");
            let counted = flow.page_lines(page, reach, false);
            assert!((counted - first).abs() < 0.06, "{mode:?}: {counted}");
            for ended in [false, true] {
                assert_eq!(flow.share(page, 0., reach, ended).1, 0.);
                assert_eq!(flow.offset_at(page, reach, 1., ended), reach);
                let mut before = 0.;
                for part in 1..40 {
                    let from = reach * part as f32 / 40.;
                    let along = flow.share(page, from, reach, ended).1;
                    assert!(along >= before);
                    before = along;
                    if along == 1. {
                        // At first it takes the end to come sooner than it does.
                        assert!(!ended && part > 35);
                        break;
                    }
                    let again = flow.offset_at(page, reach, along, ended);
                    assert!(flow.share(page, again, reach, ended).1 >= along - 0.001);
                    assert!(again <= from + 0.1, "{mode:?}: {again} for {from}");
                }
            }
        }
    }
}
