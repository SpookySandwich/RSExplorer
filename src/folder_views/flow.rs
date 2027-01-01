//! Geometry for the file pane, in logical pixels from the scroll origin.
//! Wrapped grids keep a bounded window of caption measurements.
mod count;
mod held;
mod keyboard;
mod lines;
mod navigation;
mod pictures;
pub(crate) use keyboard::{Focus, GroupSelection, Target};
mod wheel;
use super::{FolderView, GRID_LEFT, GRID_TOP, grid};
use crate::{column_header, listing::Entry};
use crate::{details::PANE_PADDING, listing::groups::Grouping, scrollbar};
use std::{collections::BTreeSet, ops::Range, sync::Arc};

const GROUP_GAP: f32 = 1.;

/// A view supplies only the label and kind of secondary content. Filesystem
/// entries and Shell pages use the same row measurement and keyboard model.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TileKind {
    Name,
    /// One line under the name.
    Property,
    Properties,
    Capacity,
}

impl TileKind {
    /// How many properties there is room for under a name of so many lines.
    pub(crate) fn shown(self, lines: usize) -> usize {
        match self {
            Self::Name => 0,
            Self::Property => 1,
            Self::Properties | Self::Capacity => 3usize.saturating_sub(lines).max(1),
        }
    }
}

pub(crate) trait Labels {
    fn label_at(&self, index: usize, extensions: bool) -> std::borrow::Cow<'_, str>;
    fn tile_kind(&self, index: usize) -> TileKind;
    fn sync_slot(&self, _index: usize) -> bool {
        false
    }
}

/// Label measurement and cache invalidation must use the same extension
/// preference for the entire layout pass.
pub(crate) struct Captions<'a, L: Labels + ?Sized> {
    pub entries: &'a L,
    pub extensions: bool,
    /// The lines a row of icons has room for even when its names are shorter.
    pub least_lines: usize,
}

/// Explorer leaves this many lines below the icons of search results.
pub(crate) const RESULT_LINES: usize = 4;

impl Labels for [Entry] {
    fn label_at(&self, index: usize, extensions: bool) -> std::borrow::Cow<'_, str> {
        self[index].display_name(extensions)
    }
    fn sync_slot(&self, index: usize) -> bool {
        // The listing knows the provider before its status is resolved.
        self[index].sync.is_some()
    }
    fn tile_kind(&self, index: usize) -> TileKind {
        if self[index].is_dir {
            TileKind::Name
        } else if self[index].is_library() {
            TileKind::Property
        } else {
            TileKind::Properties
        }
    }
}

/// One scroll handle and one set of measured geometry per view. Keyboard,
/// marquee, menu positioning and rendering all see the same layout revision.
#[derive(Clone, Default)]
pub(crate) struct Handle {
    pub scroll: gpui::ScrollHandle,
    full_icon_slots: bool,
    /// The place to open at, for a list that was in view in another size.
    held: Option<held::Held>,
    current: std::rc::Rc<std::cell::RefCell<Option<Measured>>>,
}

struct Measured {
    wheel: wheel::Wheel,
    previous_top: f32,
    backwards: bool,
    pictures: pictures::Heights,
    metrics: Metrics,
    extensions: bool,
    flow: Flow,
    /// The last row has been in view since the folder was laid out.
    ended: bool,
}

impl Handle {
    /// On opening a directory, icon rows reserve the full slot. A later
    /// view change starts a fresh layout that can fit the thumbnail heights.
    /// The same choice must apply to cached and newly decoded previews.
    pub(crate) fn opened_folder() -> Self {
        Self {
            full_icon_slots: true,
            ..Default::default()
        }
    }

    /// F5 starts a new layout without losing the current scroll position.
    /// Background directory notifications keep the user's existing layout.
    pub(crate) fn refresh_folder(&mut self) {
        if !self.full_icon_slots {
            *self = Self {
                scroll: self.scroll.clone(),
                ..Self::opened_folder()
            };
        }
    }

    pub(crate) fn moving_up(&self, top: f32) -> bool {
        let mut state = self.current.borrow_mut();
        let Some(last) = state.as_mut() else {
            return false;
        };
        if last.previous_top != top {
            last.backwards = top < last.previous_top;
            last.previous_top = top;
        }
        last.backwards
    }

    /// The items of which something is in view, in the order they are drawn.
    pub(crate) fn in_view(&self) -> Vec<usize> {
        let mut rows = Vec::new();
        if let Some(flow) = self.flow() {
            let offset = self.scroll.offset();
            let (x, y) = (-f32::from(offset.x), -f32::from(offset.y));
            let area = Rect::at(
                if flow.list() { x } else { 0. },
                y,
                flow.width,
                flow.viewport.1,
            );
            flow.visit(area, |cell| {
                if let Body::File { index } = cell.body {
                    rows.push(index);
                }
            });
        }
        rows
    }

    pub fn flow(&self) -> Option<Flow> {
        self.current.borrow().as_ref().map(|last| last.flow.clone())
    }

    pub fn measure<L: Labels + ?Sized>(
        &self,
        metrics: Metrics,
        groups: &Grouping,
        reveal: Option<usize>,
        cursor: Option<usize>,
        captions: Captions<'_, L>,
        cached_heights: impl FnOnce(f32) -> Vec<(usize, u16)>,
    ) -> Flow {
        let extensions = captions.extensions;
        let mut state = self.current.borrow_mut();
        let held = self.held.filter(|_| state.is_none());
        let changed = state
            .as_ref()
            .is_none_or(|last| last.metrics != metrics || last.extensions != extensions);
        let offset = self.scroll.offset();
        let (mut x, mut y) = (-f32::from(offset.x), -f32::from(offset.y));
        let update = |flow: &mut Flow, origin, focus, pictures: &pictures::Heights| {
            flow.measure_lines(origin, focus, metrics.scale, &captions, pictures)
        };
        let build = |focus, pictures: &pictures::Heights| {
            // Start with the entire width if actual pictures could shorten
            // the rows. Only reserve a band if the measured rows require it.
            let mut flow = if pictures.empty() {
                Flow::new(metrics, groups)
            } else {
                Flow::build(metrics, groups, Some(false))
            };
            update(&mut flow, 0., focus, pictures);
            if flow.mode.spreads() && !flow.gutter && flow.height > metrics.height
                || flow.list() && !flow.across && flow.width > metrics.width
            {
                flow = Flow::build(metrics, groups, Some(true));
                update(&mut flow, 0., focus, pictures);
            }
            flow
        };
        if changed {
            // Another size of the pane leaves the list where it is, wherever the cursor is.
            let resized = state.as_ref().is_some_and(|last| {
                last.extensions == extensions && last.metrics.resized(metrics) == metrics
            });
            let anchor = state
                .as_ref()
                .filter(|last| last.metrics.revision == metrics.revision)
                .filter(|_| !resized || metrics.mode == FolderView::List)
                .and_then(|last| last.flow.capture((x, y), cursor.filter(|_| !resized)));
            let last = state.take().filter(|last| {
                last.metrics.revision == metrics.revision
                    && last.metrics.mode == metrics.mode
                    && last.metrics.scale == metrics.scale
                    && last.metrics.count == metrics.count
            });
            let ended = last.as_ref().is_some_and(|last| last.ended);
            let mut pictures = last.map(|last| last.pictures).unwrap_or_else(|| {
                // A complete cached row is already measurable. Use it
                // before computing columns, the scrollbar and hit boxes.
                let mut heights = pictures::Heights::default();
                if !self.full_icon_slots
                    && metrics.mode.spreads()
                    && let Some(edge) = metrics.mode.icon_size(metrics.scale)
                {
                    heights.observe(metrics, cached_heights(edge).into_iter());
                }
                heights
            });
            let mut flow = build(reveal.or_else(|| anchor.map(|a| a.index)), &pictures);
            pictures.dirty = false;
            if let Some(held) = held {
                let item = flow.held_item(held);
                update(&mut flow, 0., item, &pictures);
                y = flow.held_offset(held);
            }
            if let Some(anchor) = anchor
                && reveal.is_none()
            {
                (x, y) = flow.restore(anchor, (x, y));
            } else if resized && !flow.list() {
                y = y.min((flow.height - flow.viewport.1).max(0.));
            }
            *state = Some(Measured {
                metrics,
                extensions,
                flow,
                pictures,
                wheel: Default::default(),
                previous_top: 0.,
                backwards: false,
                ended,
            });
        }
        let Measured { flow, pictures, .. } = state.as_mut().unwrap();
        let start = if flow.list() { x } else { y };
        let adjust = update(flow, start, reveal, pictures);
        if flow.list() {
            x = (x + adjust).max(0.);
        } else {
            y = (y + adjust).max(0.);
        }
        if std::mem::take(&mut pictures.dirty) && flow.gutter && flow.height <= metrics.height {
            // A fitted grid must distribute the width reclaimed from the
            // scrollbar, even when no additional column fits in that width.
            *flow = build(reveal.or(cursor), pictures);
        }
        if flow.mode.spreads() {
            y = y.min((flow.height - flow.viewport.1).max(0.));
        }
        if let Some(index) = reveal {
            (x, y) = flow.reveal(index, (x, y));
        }
        let next = gpui::point(gpui::px(-x), gpui::px(-y));
        if next != offset {
            self.scroll.set_offset(next);
        }
        flow.clone()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}
impl Rect {
    pub fn spanning(a: (f32, f32), b: (f32, f32)) -> Self {
        Self {
            left: a.0.min(b.0),
            top: a.1.min(b.1),
            right: a.0.max(b.0),
            bottom: a.1.max(b.1),
        }
    }
    pub fn at(left: f32, top: f32, width: f32, height: f32) -> Self {
        Self {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }
    fn intersects(self, other: Self) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }
    fn contains(self, p: (f32, f32)) -> bool {
        (self.left..self.right).contains(&p.0) && (self.top..self.bottom).contains(&p.1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Travel {
    Horizontal(isize),
    Vertical(isize),
    Page(isize),
    First,
    Last,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Metrics {
    pub revision: u64,
    /// Changes when an item turns out to have fewer properties than its tile had room for.
    pub properties: u64,
    pub mode: FolderView,
    pub scale: f32,
    pub compact: bool,
    pub checks: bool,
    /// Details shows the Status column. Explorer makes those rows 3 points
    /// taller (31 instead of 28) to fit the sync-state artwork.
    pub status: bool,
    pub width: f32,
    pub height: f32,
    pub row_width: f32,
    pub count: usize,
}

impl Metrics {
    /// The same list in a pane of the size of `other`.
    fn resized(self, other: Self) -> Self {
        Self {
            width: other.width,
            height: other.height,
            row_width: other.row_width,
            ..self
        }
    }
}

/// Extra Details row height Explorer adds while the Status column is shown.
const STATUS_ROW_EXTRA: f32 = 3.;

// Heights in Details don't depend on the column widths. Resolve them before
// sizing either scrollbar so short lists do not acquire a phantom gutter.
fn detail_row(scale: f32, compact: bool, status: bool) -> f32 {
    FolderView::Details.pitch_y(scale, compact)
        + if status && !compact {
            STATUS_ROW_EXTRA
        } else {
            0.
        }
}

/// The space under the headings. In compact view the rows touch, with none of it above them.
fn details_top(scale: f32, compact: bool) -> f32 {
    column_header::row_gap(scale) + if compact { 2. } else { 0. }
}

/// Either every heading of a view has a second line or none does.
fn heading_height(groups: &Grouping, scale: f32) -> f32 {
    groups.groups.first().map_or(0., |group| {
        crate::group_header::height_of(&group.label, scale)
    })
}

/// Compact Details keeps this much between a heading and its rows, and under the last of them.
const COMPACT_GROUP_LEAD: f32 = 2.;
const COMPACT_GROUP_TAIL: f32 = 3.;

/// What a group of Details takes besides its heading and its rows.
fn details_group_gap(compact: bool, collapsed: bool) -> f32 {
    if collapsed {
        COLLAPSED_GAP
    } else if compact {
        COMPACT_GROUP_LEAD + COMPACT_GROUP_TAIL
    } else {
        0.
    }
}
const COLLAPSED_GAP: f32 = 3.;

// A row's transparent lower border is part of its pitch, but the
// last one does not extend the scroll range. Keep the item box intact.
fn details_extent(bottom: f32) -> f32 {
    (bottom - 1.).max(0.)
}

/// A grid ends with its last row. In groups each of them has room below it, the last one too.
fn trailing_gap(mode: FolderView, grouped: bool) -> f32 {
    if !grouped && (mode.is_grid() || mode == FolderView::Tiles) {
        mode.row_gap()
    } else {
        0.
    }
}

pub(crate) fn details_height(
    count: usize,
    groups: &Grouping,
    scale: f32,
    compact: bool,
    status: bool,
) -> f32 {
    if count == 0 {
        return 0.;
    }
    let row = detail_row(scale, compact, status);
    let gap = details_top(scale, compact);
    if groups.groups.is_empty() {
        return details_extent(gap + count as f32 * row);
    }
    // The first heading is as far down as that of the other layouts.
    let mut height = GRID_TOP + heading_height(groups, scale) * groups.groups.len() as f32;
    if groups.collapsed.is_empty() {
        let gaps = details_group_gap(compact, false) * groups.groups.len() as f32;
        return details_extent(height + gaps + count as f32 * row);
    }
    for group in groups.groups.iter() {
        let collapsed = groups.collapsed.contains(&group.label);
        height += details_group_gap(compact, collapsed);
        if !collapsed {
            height += row * group.items.len() as f32;
        }
    }
    details_extent(height)
}

#[derive(Clone, Debug)]
struct Section {
    items: Range<usize>,
    // Row-major views advance down. List advances to the right.
    offset: f32,
    end: f32,
    heading: Option<Rect>,
    heading_min: f32,
    first_line: usize,
    lines: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Body {
    Heading(usize),
    File { index: usize },
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Cell {
    pub body: Body,
    pub rect: Rect,
}

#[derive(Clone, Debug)]
pub(crate) struct Flow {
    pub mode: FolderView,
    pub checks: bool,
    pub compact: bool,
    pub width: f32,
    pub height: f32,
    pub across: bool,
    pub viewport: (f32, f32),
    pub cell: f32,
    pub tile_label: f32,
    pub status: bool,
    pub(crate) row: f32,
    pitch: f32,
    inset: f32,
    row_offset: f32,
    /// One pixel, in points.
    pixel: f32,
    // Number of items across a visual row, or down a List column.
    capacity: usize,
    line_count: usize,
    sections: Arc<[Section]>,
    measured: lines::Lines,
    gutter: bool,
}

impl Flow {
    pub fn new(metrics: Metrics, groups: &Grouping) -> Self {
        Self::build(metrics, groups, None)
    }
    fn build(metrics: Metrics, groups: &Grouping, force_gutter: Option<bool>) -> Self {
        let Metrics {
            mode,
            scale,
            compact,
            checks,
            status,
            width,
            height,
            row_width,
            count,
            ..
        } = metrics;
        let width = width.max(1.);
        let height = height.max(1.);
        let compact = compact && mode.compacts();
        let row = if mode == FolderView::Tiles {
            56. + if status { 4. } else { 0. }
        } else if mode == FolderView::Details {
            detail_row(scale, compact, status)
        } else {
            mode.pitch_y(scale, compact)
        };
        let list = mode == FolderView::List;
        let grid_mode = mode.is_grid() || mode == FolderView::Tiles;
        let grouped = !groups.groups.is_empty();
        let heading = heading_height(groups, scale);
        let inset = if list || mode == FolderView::Content {
            GRID_LEFT
        } else if grid_mode {
            GRID_LEFT - PANE_PADDING
        } else {
            0.
        };
        let cell = if mode == FolderView::Tiles {
            super::tile_width(status)
        } else if grid_mode {
            mode.item_width(scale)
        } else if mode == FolderView::Content {
            (width - inset).max(1.)
        } else {
            row_width.max(1.)
        };
        // Determine whether the first fit needs a scrollbar, then reserve it
        // before the final fit. This avoids a different first-frame layout.
        let mut viewport = (width, height);
        let mut across = false;
        for pass in 0..=1 {
            let (capacity, pitch) = if list {
                (
                    (((viewport.1 - heading - f32::from(u8::from(grouped))) / row).floor()
                        as usize)
                        .max(1),
                    cell + super::LIST_COLUMN_GAP,
                )
            } else if mode == FolderView::Tiles {
                super::tile_columns(viewport.0 + 2. * PANE_PADDING, status)
            } else if grid_mode {
                grid(
                    f64::from(viewport.0 + 2. * PANE_PADDING),
                    0.,
                    count,
                    mode,
                    scale,
                )
            } else {
                (1, cell)
            };
            let mut sections = Vec::with_capacity(groups.groups.len().max(1));
            let mut next = if list {
                inset
            } else if mode == FolderView::Details {
                if count == 0 {
                    0.
                } else {
                    if grouped {
                        GRID_TOP
                    } else {
                        details_top(scale, compact)
                    }
                }
            } else if count == 0 {
                0.
            } else {
                // Top space belongs to the content. It scrolls away with
                // the first row and never clips the rows that follow it.
                GRID_TOP
            };
            let mut line_count = 0;
            let mut append = |items: Range<usize>, collapsed: bool, heading_min: f32| {
                let first_line = line_count;
                let lines = if collapsed {
                    0
                } else {
                    items.len().div_ceil(capacity)
                };
                line_count += lines;
                let offset = next;
                let heading = if list {
                    let width = if grouped {
                        (pitch * lines as f32 - super::LIST_COLUMN_GAP).max(heading_min)
                    } else {
                        pitch * lines.max(1) as f32 - super::LIST_COLUMN_GAP
                    };
                    next += width
                        + if grouped {
                            GROUP_GAP
                        } else {
                            super::LIST_COLUMN_GAP
                        };
                    grouped.then(|| Rect::at(offset, 0., width, heading))
                } else {
                    // Header bounds do not include the space *after* the last
                    // row. Each view leaves a different gap before the next one.
                    let gap = if mode == FolderView::Details {
                        details_group_gap(compact, collapsed)
                    } else if collapsed {
                        COLLAPSED_GAP
                    } else if mode == FolderView::Content {
                        5.
                    } else if grid_mode && mode != FolderView::Tiles {
                        3.
                    } else {
                        0.
                    };
                    next += row * lines as f32 + if grouped { heading + gap } else { 0. };
                    grouped.then(|| Rect::at(0., offset, viewport.0, heading))
                };
                sections.push(Section {
                    items,
                    offset,
                    end: next,
                    heading,
                    heading_min,
                    first_line,
                    lines,
                });
            };
            if groups.groups.is_empty() {
                append(0..count, false, 0.);
            } else {
                for group in groups.groups.iter() {
                    let min = if list {
                        crate::group_header::width(&group.label, scale)
                    } else {
                        0.
                    };
                    append(
                        group.items.clone(),
                        groups.collapsed.contains(&group.label),
                        min,
                    );
                }
            }
            if mode == FolderView::Details {
                next = details_extent(next);
            } else if count > 0 {
                next += mode.trailing_rule() - trailing_gap(mode, grouped);
            }
            if pass == 0 {
                if list
                    && (force_gutter == Some(true)
                        || next
                            - (if grouped {
                                GROUP_GAP
                            } else {
                                super::LIST_COLUMN_GAP
                            })
                            > width)
                {
                    viewport.1 = (height - scrollbar::BAND).max(1.);
                    across = true;
                    continue;
                }
                if (mode.spreads() || mode == FolderView::Tiles)
                    && force_gutter.unwrap_or(next > height)
                {
                    viewport.0 = (width - scrollbar::BAND).max(1.);
                    continue;
                }
            }
            // The Content layout fills the pane up to the scrollbar. Its
            // property columns use the same space as its selection target.
            let cell = if mode == FolderView::Content && next > height {
                (cell - scrollbar::BAND).max(1.)
            } else {
                cell
            };
            let mut flow = Self {
                mode,
                cell,
                checks,
                compact,
                tile_label: super::tile_label_width(checks, status),
                status,
                row,
                pitch,
                inset,
                pixel: 1. / scale,
                row_offset: if mode == FolderView::Details {
                    column_header::row_offset(scale)
                } else {
                    0.
                },
                sections: sections.into(),
                capacity,
                line_count,
                width: if list {
                    (next - super::LIST_COLUMN_GAP).max(width)
                } else {
                    width
                },
                height: if list { viewport.1 } else { next },
                measured: lines::Lines::default(),
                gutter: viewport.0 < width,
                across,
                viewport: (width, viewport.1),
            };
            if list {
                flow.width = flow.list_width();
            }
            return flow;
        }
        unreachable!()
    }

    pub fn list(&self) -> bool {
        self.mode == FolderView::List
    }
    /// The rows and columns of a view that has both. Each group has its own.
    pub fn extent(&self) -> Option<(usize, usize)> {
        let both = self.list() || self.mode == FolderView::Tiles || self.mode.is_grid();
        (both
            && self
                .sections
                .iter()
                .all(|section| section.heading.is_none()))
        .then(|| (self.rows(), self.columns()))
    }
    /// How far headings reach out of the room for items, to the edges of the pane.
    pub(crate) fn overhang(&self) -> (f32, f32) {
        if self
            .sections
            .iter()
            .all(|section| section.heading.is_none())
        {
            return (0., 0.);
        }
        crate::item_view::panel::overhang(self.mode)
    }
    pub(crate) fn heading_box(&self, rect: Rect) -> Rect {
        let (left, right) = self.overhang();
        Rect {
            left: rect.left - left,
            right: rect.right + right,
            ..rect
        }
    }
    /// Nothing of the same group follows this item.
    pub(crate) fn ends_group(&self, index: usize) -> bool {
        self.section(index)
            .is_none_or(|section| section.items.end == index + 1)
    }
    /// Where in its group an item is: the row and the column.
    pub fn place(&self, index: usize) -> Option<(usize, usize)> {
        self.extent()?;
        let local = index - self.section(index)?.items.start;
        let (line, lane) = (local / self.capacity, local % self.capacity);
        Some(if self.list() {
            (lane, line)
        } else {
            (line, lane)
        })
    }
    pub fn rows(&self) -> usize {
        if self.list() {
            self.capacity
        } else {
            self.line_count
        }
    }
    pub fn columns(&self) -> usize {
        if self.list() {
            self.line_count
        } else {
            self.capacity
        }
    }
    fn section(&self, index: usize) -> Option<&Section> {
        let found = self.sections.partition_point(|s| s.items.end <= index);
        self.sections
            .get(found)
            .filter(|s| s.lines > 0 && s.items.contains(&index))
    }

    fn position(&self, local: usize) -> (usize, usize) {
        let line = local / self.capacity;
        let within = local % self.capacity;
        if self.list() {
            (line, within)
        } else {
            (within, line)
        }
    }
    fn file_rect(&self, section: &Section, col: usize, row: usize) -> Rect {
        if self.list() {
            let x = self.line_start(section, col);
            let width = self.cell + self.measured.extra(section.first_line + col);
            let y =
                section.heading.map_or(0., |heading| heading.bottom + 1.) + self.row * row as f32;
            Rect::at(x, y, width, self.row - self.mode.row_gap())
        } else {
            let x = self.inset + self.pitch * col as f32;
            // Under a heading there is no edge of the column headings to line up with.
            let lift = section.heading.map_or(0., |_| self.row_offset);
            let y = self.line_start(section, row) - lift;
            let extra = if self.mode == FolderView::Tiles {
                self.measured.extra(section.first_line + row)
            } else {
                self.measured.item_extra(section.first_line + row, col)
            };
            Rect::at(x, y, self.cell, self.row + extra - self.mode.row_gap())
        }
    }
    /// Among icons, the end of the whole line with the space under it, however short the name of
    /// this item is.
    fn line_bottom(&self, index: usize) -> Option<f32> {
        let section = self.section(index).filter(|_| self.mode.is_grid())?;
        let (_, row) = self.position(index - section.items.start);
        let last = section.first_line + row + 1 == self.line_count;
        let gap = if last { self.mode.row_gap() } else { 0. };
        Some(self.line_start(section, row + 1) - gap)
    }
    pub fn item_box(&self, index: usize) -> Option<Rect> {
        let section = self.section(index)?;
        let (col, row) = self.position(index - section.items.start);
        Some(self.file_rect(section, col, row))
    }

    fn section_at(&self, point: (f32, f32)) -> Option<&Section> {
        let at = if self.list() { point.0 } else { point.1 };
        self.sections
            .get(self.sections.partition_point(|s| s.end <= at))
            .filter(|s| at >= s.offset)
    }
    pub fn is_heading(&self, point: (f32, f32)) -> bool {
        self.section_at(point)
            .and_then(|s| s.heading)
            .is_some_and(|rect| self.heading_box(rect).contains(point))
    }
    pub fn item_at(&self, point: (f32, f32)) -> Option<usize> {
        let section = self.section_at(point)?;
        let base = self.file_rect(section, 0, 0);
        if point.0 < base.left || point.1 < base.top || section.lines == 0 {
            return None;
        }
        let col = if self.list() {
            self.line_at(section, point.0)
        } else {
            ((point.0 - base.left) / self.pitch).floor() as usize
        };
        let row = if self.list() {
            ((point.1 - base.top) / self.row).floor() as usize
        } else {
            self.line_at(section, point.1)
        };
        let (line, within) = if self.list() { (col, row) } else { (row, col) };
        if line >= section.lines || within >= self.capacity {
            return None;
        }
        let index = section.items.start + line * self.capacity + within;
        (index < section.items.end && self.file_rect(section, col, row).contains(point))
            .then_some(index)
    }

    /// Only walk sections, rows and columns intersecting this rectangle.
    /// A heading is its own hit target and is never a file.
    pub fn visit(&self, area: Rect, mut visit: impl FnMut(Cell)) {
        let (start, end) = if self.list() {
            (area.left, area.right)
        } else {
            (area.top, area.bottom)
        };
        let first = self.sections.partition_point(|s| s.end <= start);
        for (index, section) in self
            .sections
            .iter()
            .enumerate()
            .skip(first)
            .take_while(|(_, s)| s.offset < end)
        {
            if let Some(rect) = section.heading
                && rect.intersects(area)
            {
                visit(Cell {
                    body: Body::Heading(index),
                    rect,
                });
            }
            if section.lines == 0 {
                continue;
            }
            let first = self.line_at(section, start);
            let last = (self.line_at(section, end) + 1).min(section.lines);
            for line in first..last {
                let begin = section.items.start + line * self.capacity;
                for i in begin..(begin + self.capacity).min(section.items.end) {
                    let (column, row) = self.position(i - section.items.start);
                    let rect = self.file_rect(section, column, row);
                    if rect.intersects(area) {
                        visit(Cell {
                            body: Body::File { index: i },
                            rect,
                        });
                    }
                }
            }
        }
    }

    /// Identify the next three visual rows without mounting extra controls.
    /// Stay outside partially visible rows and skip collapsed sections.
    pub(crate) fn near_rows(&self, area: Rect, backwards: bool) -> Vec<usize> {
        let mut near = Vec::new();
        let reach = self.row * 3.;
        let band = if backwards {
            Rect {
                top: (area.top - reach).max(0.),
                bottom: area.top,
                ..area
            }
        } else {
            Rect {
                top: area.bottom,
                bottom: area.bottom + reach,
                ..area
            }
        };
        self.visit(band, |cell| {
            if !cell.rect.intersects(area)
                && let Body::File { index } = cell.body
            {
                near.push(index);
            }
        });
        if backwards {
            near.reverse();
        }
        near.truncate(self.capacity * 3);
        near
    }

    pub fn touched(&self, area: Rect) -> BTreeSet<usize> {
        let mut result = BTreeSet::new();
        self.visit(area, |cell| {
            // The first point of a Content row still belongs to the line above it.
            let rule = self.mode == FolderView::Content && area.bottom <= cell.rect.top + 1.;
            if let Body::File { index } = cell.body
                && !rule
            {
                result.insert(index);
            }
        });
        result
    }

    /// What a band has between two points. The pixels under both belong to it.
    pub fn banded(&self, from: (f32, f32), to: (f32, f32)) -> BTreeSet<usize> {
        let mut area = Rect::spanning(from, to);
        area.right += self.pixel;
        area.bottom += self.pixel;
        self.touched(area)
    }

    pub fn reveal(&self, index: usize, current: (f32, f32)) -> (f32, f32) {
        let Some(rect) = self.item_box(index) else {
            return current;
        };
        let nearest = |offset: f32, low: f32, high: f32, extent: f32, content: f32| {
            let target = if low < offset || high - low > extent {
                low
            } else if high > offset + extent {
                high - extent
            } else {
                offset
            };
            target.clamp(0., (content - extent).max(0.))
        };
        if self.list() {
            (self.reveal_column(index, current.0), 0.)
        } else {
            // With the last row of Details goes the space a compact group has under its rows.
            let ends = self.mode == FolderView::Details
                && self
                    .sections
                    .last()
                    .is_some_and(|s| s.items.end == index + 1);
            let bottom = if ends {
                self.height
            } else {
                self.line_bottom(index).unwrap_or(rect.bottom)
                    + self.mode.trailing_rule()
                    + self.row_offset
            };
            (
                0.,
                nearest(
                    current.1,
                    // Details goes by the selection, which is not in the middle of its row.
                    if rect.top <= GRID_TOP {
                        0.
                    } else {
                        rect.top + self.row_offset
                    },
                    bottom,
                    self.viewport.1,
                    self.height,
                ),
            )
        }
    }
}
