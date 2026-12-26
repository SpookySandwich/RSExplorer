//! Windows reports notches as a user-configured number of lines. Measure those
//! lines in the item view, leaving continuous trackpad and touch input to GPUI.
use super::{Flow, FolderView, Handle};
use gpui::{ScrollDelta, point, px};
use windows::Win32::UI::WindowsAndMessaging::{SPI_GETWHEELSCROLLLINES, SystemParametersInfoW};

#[derive(Default)]
pub(super) struct Wheel {
    pending: f32,
}

impl Wheel {
    fn lines(&mut self, delta: f32, per_notch: u32) -> usize {
        if per_notch == 0 || delta == 0. || !delta.is_finite() {
            return 0;
        }
        if self.pending.signum() != delta.signum() {
            self.pending = 0.;
        }
        self.pending += delta;
        let ticks = ((self.pending.abs() + 0.001) / per_notch as f32).floor();
        let count = ticks * per_notch as f32;
        self.pending -= count.copysign(delta);
        count as usize
    }
}

impl Handle {
    pub(crate) fn arrow(&self, position: f32, forward: bool) -> f32 {
        self.current
            .borrow()
            .as_ref()
            .map_or(position, |m| m.flow.scroll_rows(position, 1, forward))
    }
    pub(crate) fn wheel(&self, delta: ScrollDelta) -> bool {
        let ScrollDelta::Lines(lines) = delta else {
            return false;
        };
        let mut state = self.current.borrow_mut();
        let Some(state) = state.as_mut() else {
            return false;
        };
        let flow = &state.flow;
        if flow.line_count == 0 {
            return false;
        }
        let offset = self.scroll.offset();
        let next = if flow.list() {
            if !flow.across {
                return false;
            }
            let change = if lines.y == 0. { lines.x } else { lines.y };
            if change == 0. {
                return false;
            }
            let x = flow.column_step(-f32::from(offset.x), change < 0.);
            point(px(-x), px(0.))
        } else {
            if lines.y == 0. || flow.height <= flow.viewport.1 {
                return false;
            }
            // GPUI has already applied this setting to the delta. Use it only
            // as the threshold for high-resolution fractional wheel events.
            let mut unit = 1u32;
            unsafe {
                let _ = SystemParametersInfoW(
                    SPI_GETWHEELSCROLLLINES,
                    0,
                    Some((&mut unit as *mut u32).cast()),
                    Default::default(),
                );
            }
            let count = state.wheel.lines(lines.y, unit);
            if count == 0 {
                return true;
            }
            let y = flow.scroll_rows(-f32::from(offset.y), count, lines.y < 0.);
            point(px(0.), px(-y))
        };
        if next != offset {
            self.scroll.set_offset(next);
        }
        true
    }
}

impl Flow {
    /// Count a page from a row boundary. The first page has a top margin
    /// and later pages can start halfway through a row. Neither changes
    /// how many lines fit on the next notch. The landing edge, below, is
    /// still relative to the current scroll offset.
    fn wheel_step(&self, count: usize, first: usize, end: usize, extent: f32) -> usize {
        let visible = end.saturating_sub(first);
        let ordinary = count.min(visible.saturating_sub(1).max(1));
        if count <= 1
            || !(self.mode.is_grid() || self.mode == FolderView::Tiles)
            || self.sections.len() != 1
            || self.sections[0].heading.is_some()
            || first >= self.line_count
        {
            return ordinary;
        }

        let section = &self.sections[0];
        let origin = self.line_start(section, first);
        // A full notch and one unchanged row can fit exactly in a regular
        // grid. For shorter pages and expanded captions Explorer counts
        // boundaries strictly inside the viewport. Use measured positions
        // for both decisions, including rows shortened by a landscape image.
        let requested = count.saturating_add(1);
        if requested <= self.line_count - first {
            let height = self.line_start(section, first + requested) - origin;
            if height < extent || (height == extent && height == self.row * requested as f32) {
                return count;
            }
        }
        let rows = self
            .line_at(section, origin + extent - 0.01)
            .saturating_sub(first);
        count.min(rows.saturating_sub(1).max(1))
    }

    /// Where a line starts, with the heading of each group counted as one. The first row under a
    /// heading starts where that ends. Says as well whether this is a row under another one.
    fn grouped_edge(&self, line: usize) -> (f32, bool) {
        let mut before = 0;
        for section in self.sections.iter() {
            let Some(heading) = section.heading else {
                break;
            };
            match line - before {
                0 => return (heading.top, false),
                1 if section.lines > 0 => return (heading.bottom, false),
                row if row <= section.lines => {
                    return (self.line_start(section, row - 1), true);
                }
                _ => before += 1 + section.lines,
            }
        }
        (self.height, false)
    }

    /// Among groups File Explorer turns the wheel by lines and headings alike.
    fn scroll_grouped(&self, y: f32, count: usize, forward: bool, max: f32) -> f32 {
        let total = self.line_count + self.sections.len();
        let start = |line| self.grouped_edge(line).0;
        // The rule between two rows of Content belongs to the upper one.
        let end = |line| {
            let (edge, row) = self.grouped_edge(line + 1);
            edge + if row { self.mode.trailing_rule() } else { 0. }
        };
        let count_while = |holds: &dyn Fn(usize) -> bool| {
            let (mut low, mut high) = (0, total);
            while low < high {
                let middle = (low + high) / 2;
                if holds(middle) {
                    low = middle + 1;
                } else {
                    high = middle;
                }
            }
            low
        };
        let page = self.viewport.1;
        let first = count_while(&|line| start(line) < y - 0.01);
        let last = count_while(&|line| end(line) <= y + page + 0.01);
        let step = count.min(last.saturating_sub(first + 1).max(1));
        if forward {
            let next = if last + step >= total {
                max
            } else {
                end(last + step - 1) - page
            };
            next.clamp(y, (y + page).min(max))
        } else {
            let next = first.checked_sub(step).filter(|&line| line > 0);
            next.map_or(0., start).clamp((y - page).max(0.), y)
        }
    }

    /// Align the trailing edge on the way down and the leading edge on the
    /// way up. Keep one line visible when icons are larger than the wheel step.
    pub(super) fn scroll_rows(&self, y: f32, count: usize, forward: bool) -> f32 {
        let max = (self.height - self.viewport.1).max(0.);
        // A resize or changed height estimate can invalidate the old offset
        // before the scroll handle has received its new bounds.
        let y = y.clamp(0., max);
        if self.line_count == 0 || count == 0 || max == 0. {
            return y;
        }
        if self.sections[0].heading.is_some() {
            return self.scroll_grouped(y, count, forward, max);
        }
        // Details uses the visible edges of the selection, not the full
        // hit target. Use the same edges for counting and landing, so a
        // partially visible row cannot consume an extra wheel step.
        // Coordinates include the scrollable header gap. Apply the same
        // alignment used for the row focus ring to both viewport edges.
        let inset = self.row_offset;
        let extent = (self.viewport.1 - self.mode.trailing_rule() - inset).max(1.);
        let top = (y - inset).max(0.);
        let mut first = self.visual_line(top).min(self.line_count - 1);
        if self.span(first).0 + 0.01 < top {
            first += 1;
        }
        let end = self.visual_line(y + extent + 0.01).min(self.line_count);
        let step = self.wheel_step(count, first, end, extent);
        let next = if forward {
            let target = end.saturating_add(step);
            if target >= self.line_count {
                max
            } else {
                self.span(target - 1).1 + self.mode.row_gap() - extent
            }
        } else {
            let target = first.saturating_sub(step);
            if target == 0 {
                0.
            } else {
                self.span(target).0 + inset
            }
        };
        // When even a single item cannot fit, advance through its contents.
        if forward {
            next.clamp(y.min(max), (y + extent).min(max))
        } else {
            next.clamp((y - extent).max(0.), y).min(max)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Metrics, tests::metrics};
    use super::*;
    use crate::listing::groups::{Group, Grouping};

    /// As File Explorer went at 200% over files grouped by type, notch by notch: eight down, then
    /// six up. What was at the top each time, and how far from the edge.
    #[test]
    fn the_wheel_counts_the_heading_of_a_group_as_a_line() {
        let mut start = 0;
        let groups = [
            1, 1, 1, 1, 1, 1, 1, 7, 1, 1, 1, 1, 1, 2, 1, 1, 4, 1, 1, 3, 20,
        ]
        .map(|count| {
            let items = start..start + count;
            start = items.end;
            Group {
                label: format!("{start}").into(),
                items,
            }
        });
        let grouping = Grouping {
            groups: groups.into_iter().collect(),
            ..Default::default()
        };
        let measured = Metrics {
            scale: 2.,
            height: 489.5,
            ..metrics(FolderView::Details, start)
        };
        let flow = Flow::new(measured, &grouping);
        let heading = |group: usize| flow.sections[group].heading.unwrap();
        let row = |group: usize, row| flow.line_start(&flow.sections[group], row);
        let mut y = 0.;
        for (forward, expected) in [
            (true, heading(1).top + 6.5),
            (true, heading(2).bottom + 12.5),
            (true, heading(4).top + 7.5),
            (true, heading(5).bottom + 12.5),
            (true, heading(7).top + 7.5),
            (true, row(7, 2) + 8.5),
            (true, row(7, 5) + 3.5),
            (true, heading(8).bottom + 1.5),
            (false, row(7, 6)),
            (false, row(7, 3)),
            (false, heading(7).bottom),
            (false, heading(6).top),
            (false, heading(4).bottom),
            (false, heading(3).top),
        ] {
            y = flow.scroll_rows(y, 3, forward);
            assert_eq!(y, expected);
        }
        let end = flow.scroll_rows(flow.height, 3, true);
        assert_eq!(end, flow.height - flow.viewport.1);
        assert_eq!(flow.scroll_rows(heading(1).top, 3, false), 0.);
    }

    #[test]
    fn high_resolution_notches_only_scroll_once() {
        let mut wheel = Wheel::default();
        assert_eq!(wheel.lines(-1.5, 3), 0);
        assert_eq!(wheel.lines(-1.5, 3), 3);
        assert_eq!(wheel.lines(9., 3), 9);
        assert_eq!(wheel.lines(-2., 3), 0);
        assert_eq!(wheel.lines(2., 3), 0);
        assert_eq!(wheel.lines(1., 3), 3);
        assert_eq!(wheel.lines(1., 1), 1);
    }
}
