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
