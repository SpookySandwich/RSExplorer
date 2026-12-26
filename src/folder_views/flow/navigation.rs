//! Directional and page navigation through the same lines used for painting.
//! A line is a column in List and a row in all other layouts.
use super::{Flow, Section, Travel};

#[derive(Clone, Copy)]
pub(super) struct Anchor {
    pub(super) index: usize,
    offset: f32,
    focused: bool,
}

impl Flow {
    /// List scrolls by whole columns. Only horizontal precision input scrolls continuously.
    pub(super) fn column_offset(&self, line: usize) -> f32 {
        if line == 0 { 0. } else { self.span(line).0 }
    }

    pub(super) fn column_step(&self, x: f32, forward: bool) -> f32 {
        let last = self.line_count.saturating_sub(1);
        let current = self.visual_line(x + 0.01).min(last);
        let line = if forward {
            (current + 1).min(last)
        } else if self.column_offset(current) + 0.5 < x {
            current
        } else {
            current.saturating_sub(1)
        };
        self.column_offset(line)
    }

    pub(super) fn list_width(&self) -> f32 {
        let right = self.sections.last().map_or(0., |s| {
            s.heading
                .map_or(s.end - crate::folder_views::LIST_COLUMN_GAP, |h| h.right)
        });
        // The last column can occupy the leading position even if short.
        if self.across && self.line_count > 0 {
            right.max(self.column_offset(self.line_count - 1) + self.viewport.0)
        } else {
            right.max(self.viewport.0)
        }
    }

    pub(super) fn reveal_column(&self, index: usize, x: f32) -> f32 {
        let Some(section) = self.section(index) else {
            return x;
        };
        let line = section.first_line + (index - section.items.start) / self.capacity;
        let (left, right) = self.span(line);
        if left < x {
            return self.column_offset(line);
        }
        if right <= x + self.viewport.0 {
            return x;
        }
        let min = right - self.viewport.0;
        let mut first = line;
        while first > 0 && self.column_offset(first - 1) >= min {
            first -= 1;
        }
        self.column_offset(first)
    }

    pub(super) fn capture(&self, pos: (f32, f32), cursor: Option<usize>) -> Option<Anchor> {
        let last = self.line_count.checked_sub(1)?;
        if let Some(index) = cursor
            && self.item_box(index).is_some()
            && self.reveal(index, pos) == pos
        {
            return Some(Anchor {
                index,
                offset: 0.,
                focused: true,
            });
        }
        let origin = if self.list() { pos.0 } else { pos.1 };
        let line = self.visual_line(origin).min(last);
        Some(Anchor {
            index: self.on_line(line, 0),
            offset: origin - self.span(line).0,
            focused: false,
        })
    }

    pub(super) fn restore(&self, anchor: Anchor, current: (f32, f32)) -> (f32, f32) {
        if anchor.focused {
            return self.reveal(anchor.index, current);
        }
        let Some(cell) = self.item_box(anchor.index) else {
            return current;
        };
        if self.list() {
            (
                (cell.left + anchor.offset).clamp(0., (self.width - self.viewport.0).max(0.)),
                0.,
            )
        } else {
            (
                0.,
                (cell.top + anchor.offset).clamp(0., (self.height - self.viewport.1).max(0.)),
            )
        }
    }

    fn line_section(&self, line: usize) -> &Section {
        &self.sections[self
            .sections
            .partition_point(|s| s.first_line + s.lines <= line)]
    }

    pub(super) fn on_line(&self, line: usize, lane: usize) -> usize {
        let section = self.line_section(line);
        let start = section.items.start + (line - section.first_line) * self.capacity;
        (start + lane).min(section.items.end - 1)
    }

    pub(super) fn span(&self, line: usize) -> (f32, f32) {
        let section = self.line_section(line);
        let local = line - section.first_line;
        if self.list() {
            let start = self.line_start(section, local);
            (start, start + self.cell + self.measured.extra(line))
        } else {
            (
                self.line_start(section, local),
                self.line_start(section, local + 1) - self.mode.row_gap(),
            )
        }
    }

    /// Page Down goes to the last fully visible line, then one screen with one
    /// overlapping line. Search in coordinates, so tall labels and group headers
    /// occupy their actual height. Oversized lines still advance by one.
    fn page_line(&self, current: usize, origin: f32, forward: bool) -> usize {
        let extent = if self.list() {
            self.viewport.0
        } else {
            self.viewport.1
        };
        let (start, end) = self.span(current);
        let edge = if forward { origin + extent } else { origin };
        let within = |line| {
            let (a, b) = self.span(line);
            if forward {
                b <= edge + 0.01
            } else {
                a >= edge - 0.01
            }
        };
        let step = if forward { 1 } else { -1 };
        let neighbor = current.saturating_add_signed(step).min(self.line_count - 1);
        if neighbor == current {
            return current;
        }
        let limit = if within(neighbor) {
            edge
        } else if forward {
            start + extent
        } else {
            end - extent
        };
        let mut line = neighbor;
        // Walk at most a screen. A stale cursor far offscreen must not force
        // O(directory size) probes to find the visible edge.
        let fits = |line| {
            let (a, b) = self.span(line);
            if forward {
                b <= limit + 0.01
            } else {
                a >= limit - 0.01
            }
        };
        if start < origin - extent || end > origin + 2. * extent {
            let (mut lo, mut hi) = if forward {
                (neighbor, self.line_count)
            } else {
                (0, neighbor + 1)
            };
            while lo < hi {
                let mid = (lo + hi) / 2;
                if fits(mid) == forward {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            return if forward {
                lo.saturating_sub(1).max(neighbor)
            } else {
                lo.min(neighbor)
            };
        }
        while let Some(next) = line
            .checked_add_signed(step)
            .filter(|&i| i < self.line_count)
        {
            if !fits(next) {
                break;
            }
            line = next;
        }
        line
    }

    pub(super) fn travel_from(
        &self,
        current: Option<usize>,
        direction: Travel,
        origin: f32,
    ) -> Option<usize> {
        let last = self.line_count.checked_sub(1)?;
        let first_item = || self.on_line(0, 0);
        let last_item = || self.on_line(last, self.capacity - 1);
        let delta = match direction {
            Travel::First => return Some(first_item()),
            Travel::Last => return Some(last_item()),
            Travel::Horizontal(n) | Travel::Vertical(n) | Travel::Page(n) => n,
        };
        let index = current
            .filter(|&i| self.section(i).is_some())
            .unwrap_or_else(first_item);
        let section = self.section(index)?;
        let position = index - section.items.start;
        let lane = position % self.capacity;
        let line = section.first_line + position / self.capacity;
        let along = if self.list() {
            matches!(direction, Travel::Vertical(_))
        } else {
            matches!(direction, Travel::Horizontal(_))
        };
        if along {
            let next = index.checked_add_signed(delta);
            if let Some(next) = next.filter(|i| section.items.contains(i)) {
                return Some(next);
            }
            let adjacent = line.checked_add_signed(delta).filter(|&i| i <= last)?;
            return Some(self.on_line(adjacent, if delta > 0 { 0 } else { self.capacity - 1 }));
        }
        let page = matches!(direction, Travel::Page(_));
        let next = if page {
            self.page_line(line, origin, delta > 0)
        } else {
            line.saturating_add_signed(delta).min(last)
        };
        if next == line {
            return page.then(|| if delta > 0 { last_item() } else { first_item() });
        }
        Some(self.on_line(next, lane))
    }
}
