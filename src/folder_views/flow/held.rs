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
