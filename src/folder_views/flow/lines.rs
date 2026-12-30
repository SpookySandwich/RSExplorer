//! Variable heights for icon rows and variable widths for List columns. Only
//! measure lines near the viewport or keyboard destination. Prefix sums let
//! painting, paging and hit testing seek without scanning the entire folder.
use super::{Flow, Labels, Section, TileKind};
use crate::{
    folder_views::captions::{self, Wrap},
    list_text::Measurer,
};
use std::sync::Arc;

const RETAIN_LINES: usize = 512;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Item {
    pub(super) wrap: Wrap,
    pub(super) extra: f32,
}

#[derive(Clone, Debug)]
struct Line {
    number: usize,
    items: Arc<[Item]>,
    trim: f32,
    extra: f32,
    through: f32,
}

#[derive(Clone, Default, Debug)]
pub(super) struct Lines {
    known: Arc<Vec<Line>>,
    estimate: f32,
}

impl Lines {
    fn index(&self, line: usize) -> usize {
        self.known.partition_point(|row| row.number < line)
    }

    fn before(&self, line: usize) -> f32 {
        let prior = self.index(line);
        let sum = prior.checked_sub(1).map_or(0., |i| self.known[i].through);
        sum + (line - prior) as f32 * self.estimate
    }

    pub(super) fn extra(&self, line: usize) -> f32 {
        self.known
            .get(self.index(line))
            .filter(|r| r.number == line)
            .map_or(self.estimate, |r| r.extra)
    }

    pub(super) fn item_extra(&self, line: usize, column: usize) -> f32 {
        self.known
            .get(self.index(line))
            .filter(|r| r.number == line)
            .and_then(|row| row.items.get(column).map(|item| item.extra - row.trim))
            .unwrap_or(0.)
    }

    pub(super) fn item(&self, line: usize, column: usize) -> Option<Item> {
        self.known
            .get(self.index(line))
            .filter(|r| r.number == line)?
            .items
            .get(column)
            .copied()
    }
}

impl Flow {
    fn line_origin(&self, section: &Section) -> f32 {
        if self.list() {
            section.offset
        } else {
            section.heading.map_or(section.offset, |r| {
                // The Details hit target extends two points above the selection.
                r.bottom
                    + if self.mode == super::FolderView::Details {
                        let lead = if self.compact {
                            super::COMPACT_GROUP_LEAD
                        } else {
                            0.
                        };
                        lead - 1.
                    } else {
                        1.
                    }
            })
        }
    }

    fn minimum_pitch(&self) -> f32 {
        if self.list() { self.pitch } else { self.row }
    }

    pub(super) fn line_start(&self, section: &Section, line: usize) -> f32 {
        let extra = self.measured.before(section.first_line + line)
            - self.measured.before(section.first_line);
        self.line_origin(section) + line as f32 * self.minimum_pitch() + extra
    }

    pub(super) fn line_at(&self, section: &Section, y: f32) -> usize {
        let start = self.line_origin(section);
        if self.measured.known.is_empty() {
            return (((y - start) / self.minimum_pitch()).floor() as usize).min(section.lines);
        }
        // Upper bound, including the trailing gap of each row.
        let (mut low, mut high) = (0, section.lines);
        while low < high {
            let mid = (low + high) / 2;
            if self.line_start(section, mid + 1) <= y {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        low
    }

    pub(crate) fn caption(&self, index: usize) -> Option<Wrap> {
        if self.measured.known.is_empty()
            || !(self.mode.spreads() || self.mode == super::FolderView::Tiles)
        {
            return None;
        }
        let section = self.section(index)?;
        let local = index - section.items.start;
        self.measured
            .item(
                section.first_line + local / self.capacity,
                local % self.capacity,
            )
            .map(|i| i.wrap)
    }

    pub(super) fn visual_line(&self, y: f32) -> usize {
        let i = self.sections.partition_point(|s| s.end <= y);
        self.sections
            .get(i)
            .map_or(self.line_count.saturating_sub(1), |section| {
                section.first_line + self.line_at(section, y)
            })
    }

    /// Retain the leading visible line while refining positions that were outside
    /// the viewport. The caller applies the correction before revealing a target.
    pub(super) fn measure_lines<L: Labels + ?Sized>(
        &mut self,
        origin: f32,
        target: Option<usize>,
        scale: f32,
        captions: &super::Captions<'_, L>,
        pictures: &super::pictures::Heights,
    ) -> f32 {
        let super::Captions {
            entries,
            extensions,
            least_lines,
        } = *captions;
        let icons = self.mode.spreads();
        let list = self.list();
        let tiles = self.mode == super::FolderView::Tiles;
        if self.line_count == 0 || !(icons || list || tiles) {
            return 0.;
        }
        let first = self.visual_line(origin).min(self.line_count - 1);
        let focus = target.and_then(|i| {
            self.section(i)
                .map(|s| s.first_line + (i - s.items.start) / self.capacity)
        });
        let extent = if list {
            self.viewport.0
        } else {
            self.viewport.1
        };
        let page = (extent / self.minimum_pitch()).ceil().max(1.) as usize + 1;
        let page = if icons && !pictures.empty() {
            page.max(self.visual_line(origin + extent).saturating_sub(first) + 2)
        } else {
            page
        };
        let covers = |line: usize| {
            let start = line.saturating_sub(1);
            let end = (line + page).min(self.line_count);
            self.measured.index(end) - self.measured.index(start) == end - start
        };
        let covered = covers(first) && focus.is_none_or(covers);
        if covered && !pictures.dirty {
            return 0.;
        }

        let range = |line: usize| line.saturating_sub(page)..(line + 2 * page).min(self.line_count);
        let mut old = self.measured.known.as_ref().clone();
        if old.len() > RETAIN_LINES.max(6 * page) {
            old.retain(|r| {
                r.number.abs_diff(first) < page * 3
                    || focus.is_some_and(|f| r.number.abs_diff(f) < page * 3)
            });
        }
        let mut labels = if !covered { Measurer::new(scale) } else { None };
        let line_height = captions::line_height(scale);
        let width = self.mode.label_width(scale);
        let mut extra_rows = Vec::new();
        if let Some(labels) = labels.as_mut() {
            for number in range(first).chain(
                focus
                    .into_iter()
                    .flat_map(range)
                    .filter(|n| !range(first).contains(n)),
            ) {
                if old.binary_search_by_key(&number, |row| row.number).is_ok() {
                    continue;
                }
                let slot = self
                    .sections
                    .partition_point(|s| s.first_line + s.lines <= number);
                let Some(section) = self.sections.get(slot) else {
                    continue;
                };
                let start = section.items.start + (number - section.first_line) * self.capacity;
                let end = (start + self.capacity).min(section.items.end);
                if list {
                    let widest = (start..end)
                        .map(|i| labels.width(&entries.label_at(i, extensions)))
                        .fold(0f32, f32::max);
                    let width = (widest + crate::folder_views::list_insets(self.checks))
                        .min(crate::folder_views::LIST_MAX_WIDTH);
                    extra_rows.push(Line {
                        number,
                        items: Arc::default(),
                        trim: 0.,
                        extra: (width - self.cell).max(0.),
                        through: 0.,
                    });
                    continue;
                }
                let mut extra = if tiles {
                    0.
                } else {
                    (least_lines - 1) as f32 * line_height
                };
                let items = (start..end)
                    .map(|index| {
                        let name = entries.label_at(index, extensions);
                        let item = if tiles {
                            // The name may take two lines. A wrapped title replaces the
                            // size field and the gap before it. Unlike icon captions,
                            // selection and hit boxes span the full height of the row.
                            let wrap = Wrap::tile(&name, self.tile_label, labels);
                            let kind = entries.tile_kind(index);
                            let text = if kind == TileKind::Capacity {
                                3. * line_height + 2.
                            } else {
                                let lines = wrap.lines();
                                crate::folder_views::tile_text(lines, kind.shown(lines), scale)
                            };
                            // Two points above and below, and the gap to the next row.
                            extra = extra.max(text + 8. - self.row);
                            Item { wrap, extra: 0. }
                        } else {
                            let wrap = if entries.sync_slot(index) {
                                Wrap::synced(&name, width, labels)
                            } else {
                                Wrap::new(&name, width, labels)
                            };
                            Item {
                                wrap,
                                extra: (wrap.lines() - 1) as f32 * line_height,
                            }
                        };
                        extra = extra.max(item.extra);
                        item
                    })
                    .collect::<Vec<_>>();
                extra_rows.push(Line {
                    number,
                    items: items.into(),
                    trim: 0.,
                    extra,
                    through: 0.,
                });
            }
        }
        if extra_rows.is_empty() && !pictures.dirty {
            return 0.;
        }
        if old.is_empty() && extra_rows.is_empty() {
            return 0.;
        }
        old.extend(extra_rows);
        old.sort_unstable_by_key(|r| r.number);
        if icons && (!pictures.empty() || pictures.dirty) {
            let edge = self.mode.icon_size(scale).unwrap();
            for row in &mut old {
                let start = self.on_line(row.number, 0);
                let trim = pictures.trim(start..start + row.items.len(), edge, scale);
                row.extra += row.trim - trim;
                row.trim = trim;
            }
        }
        let mut total = 0.;
        for row in &mut old {
            total += row.extra;
            row.through = total;
        }
        // Freeze a sample of the first viewport for unseen lines. A constant
        // guess prevents the scrollbar drifting while the user scrolls.
        let estimate = if self.measured.known.is_empty() {
            (total.max(0.) / old.len() as f32 * scale).round() / scale
        } else {
            self.measured.estimate
        };
        let next = Lines {
            known: Arc::new(old),
            estimate,
        };
        let delta = |line| next.before(line) - self.measured.before(line);
        let previous_end = if list { self.width } else { self.height };
        let anchor = delta(first);
        let mut column = self.inset;
        for section in Arc::make_mut(&mut self.sections) {
            if list && let Some(rect) = &mut section.heading {
                // A long label can be wider than every item in its group.
                // Only the header spans this extra space.
                let extra = next.before(section.first_line + section.lines)
                    - next.before(section.first_line);
                let width = (self.pitch * section.lines as f32 + extra
                    - crate::folder_views::LIST_COLUMN_GAP)
                    .max(section.heading_min);
                section.offset = column;
                rect.left = column;
                rect.right = column + width;
                column = rect.right + super::GROUP_GAP;
                section.end = column;
                continue;
            }
            let dy = delta(section.first_line);
            section.offset += dy;
            section.end += delta(section.first_line + section.lines);
            if let Some(rect) = &mut section.heading {
                if list {
                    rect.left = section.offset;
                    rect.right = section.end;
                } else {
                    rect.top += dy;
                    rect.bottom += dy;
                }
            }
        }
        let end = self.sections.last().map_or(0., |s| {
            s.end - super::trailing_gap(self.mode, s.heading.is_some())
        });
        self.measured = next;
        if list {
            self.width = self.list_width();
        } else {
            self.height = end;
        }
        let next_end = if list { self.width } else { self.height };
        if origin > 0. && (origin + extent - previous_end).abs() < 0.5 {
            (next_end - extent).max(0.) - origin
        } else {
            anchor
        }
    }
}
