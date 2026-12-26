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

    #[cfg(test)]
    fn travel(&self, current: Option<usize>, direction: Travel) -> Option<usize> {
        self.travel_from(current, direction, 0.)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::groups::Group;
    use Travel::*;

    pub(super) fn metrics(mode: FolderView, count: usize) -> Metrics {
        Metrics {
            revision: 1,
            properties: 0,
            mode,
            count,
            width: 990.,
            height: 300.,
            compact: false,
            checks: false,
            status: false,
            row_width: if mode == FolderView::List { 132. } else { 609. },
            scale: 1.,
        }
    }

    #[test]
    fn lookahead_keeps_partial_rows_visible_and_reverses_direction() {
        let flow = Flow::new(metrics(FolderView::Large, 500_000), &Grouping::default());
        let area = Rect::at(0., 820., flow.width, 300.);
        let visible = flow.touched(area);
        let below = flow.near_rows(area, false);
        let above = flow.near_rows(area, true);
        assert!(!below.is_empty() && !above.is_empty());
        assert!(below.iter().all(|i| i > visible.last().unwrap()));
        assert!(above.iter().all(|i| i < visible.first().unwrap()));
        assert!(above.windows(2).all(|p| p[0] > p[1]));
        assert!(below.len() <= flow.columns() * 3);
    }

    #[test]
    fn keyboard_starts_at_the_first_visible_file_without_selecting_it() {
        let mut spec = metrics(FolderView::Details, 87);
        spec.height = 691.;
        let view = Flow::new(spec, &Grouping::default());
        assert_eq!(view.travel(None, Vertical(-1)), None);
        assert_eq!(view.travel(None, Vertical(1)), Some(1));
        assert_eq!(view.travel(Some(4), Page(1)), Some(23));
        assert_eq!(view.travel(Some(23), Page(1)), Some(46));
        let y = view.reveal(46, (0., 0.)).1;
        assert_eq!(view.travel_from(Some(42), Page(-1), y), Some(23));
        assert_eq!(view.travel_from(Some(23), Page(-1), y), Some(0));

        let groups = Grouping {
            groups: vec![
                Group {
                    label: "hidden".into(),
                    items: 0..31,
                },
                Group {
                    label: "files".into(),
                    items: 31..87,
                },
            ]
            .into(),
            collapsed: [Arc::<str>::from("hidden")].into(),
            ..Default::default()
        };
        let view = Flow::new(spec, &groups);
        assert_eq!(
            view.height,
            details_height(spec.count, &groups, spec.scale, spec.compact, spec.status)
        );
        assert_eq!(view.travel(None, First), Some(31));
        assert_eq!(view.travel(None, Vertical(1)), Some(32));
        assert_eq!(view.travel(Some(31), Vertical(-1)), None);
    }

    #[test]
    fn landscape_rows_follow_the_tallest_loaded_frame_and_reclaim_the_gutter() {
        // Real 96-DPI shell view: 685 px, six items across, one document
        // in each outer row. Middle row has six landscape thumbnails.
        let spec = Metrics {
            width: 675.,
            height: 340.,
            ..metrics(FolderView::Large, 15)
        };
        let entries = (0..15)
            .map(|i| {
                crate::listing::Record::file(
                    format!("Frame {i:02}.png").into(),
                    false,
                    None,
                    None,
                    false,
                )
            })
            .collect::<Vec<_>>();
        let handle = Handle::default();
        let layout = |revision| {
            handle.measure(
                Metrics { revision, ..spec },
                &Grouping::default(),
                None,
                None,
                Captions {
                    entries: &entries[..],
                    extensions: true,
                    least_lines: 1,
                },
                |_| Vec::new(),
            )
        };
        let before = layout(8);
        assert_eq!(before.columns(), 6);
        assert!(before.gutter);
        assert_eq!(before.item_box(0).unwrap().top, 6.);
        assert_eq!(before.height, 356.);
        assert!(!handle.thumbnails(7, [(0, 62)].into_iter()));
        let subset = (0..15)
            .filter(|i| ![1, 11, 14].contains(i))
            .map(|i| (i, 62));
        assert!(handle.thumbnails(8, subset));
        assert_eq!(layout(8).height, before.height);
        assert!(handle.thumbnails(8, [(11, 58)].into_iter()));
        let flow = layout(8);
        assert_eq!(flow.height, 322.);
        assert!(!flow.gutter);
        assert_eq!(flow.item_box(6), Some(Rect::at(9., 123., 105., 82.)));
        assert_eq!(flow.item_box(7), Some(Rect::at(120., 123., 105., 82.)));
        assert_eq!(flow.item_box(12), Some(Rect::at(9., 206., 105., 116.)));
        assert_eq!(flow.item_at((33., 204.)), Some(6));
        assert_eq!(flow.item_at((33., 205.)), None);
        assert_eq!(flow.item_at((33., 206.)), Some(12));
        assert_eq!(flow.travel(Some(6), Vertical(1)), Some(12));
        assert_eq!(flow.touched(Rect::at(14., 123., 500., 82.)).len(), 5);
        // Repainting must not become a permanent animation.
        assert!(!handle.thumbnails(8, [(11, 58), (3, 62), (14, 96)].into_iter()));
        assert_eq!(layout(9).height, before.height);

        // A warm listing must have its final geometry on its first frame,
        // including the reclaimed gutter, and survive subsequent resizes.
        let warm = handle.measure(
            Metrics {
                revision: 10,
                ..spec
            },
            &Grouping::default(),
            None,
            None,
            Captions {
                entries: &entries[..],
                extensions: true,
                least_lines: 1,
            },
            |edge| {
                assert_eq!(edge, 96.);
                (6..12).map(|index| (index, 62)).collect()
            },
        );
        assert_eq!(warm.height, flow.height);
        assert_eq!(warm.item_box(12), flow.item_box(12));
        assert_eq!(warm.item_at((33., 206.)), Some(12));
        assert!(!warm.gutter);
        assert_eq!(layout(10).height, warm.height);
        assert_eq!(layout(11).height, before.height);
    }

    #[test]
    fn first_visible_photo_stays_put_when_a_preceding_row_is_measured() {
        let spec = Metrics {
            width: 675.,
            height: 357.,
            ..metrics(FolderView::Large, 120)
        };
        let entries = (0..120)
            .map(|i| {
                crate::listing::Record::file(
                    format!("frame{i}.png").into(),
                    false,
                    None,
                    None,
                    false,
                )
            })
            .collect::<Vec<_>>();
        let handle = Handle::default();
        let layout = || {
            handle.measure(
                Metrics {
                    revision: 15,
                    ..spec
                },
                &Grouping::default(),
                None,
                None,
                Captions {
                    entries: &entries[..],
                    extensions: true,
                    least_lines: 1,
                },
                |_| Vec::new(),
            )
        };
        assert_eq!(layout().item_box(12).unwrap().top, 240.);
        handle
            .scroll
            .set_offset(gpui::point(gpui::px(0.), gpui::px(-248.)));
        assert!(handle.thumbnails(15, (0..6).map(|i| (i, 62))));
        let after = layout();
        assert_eq!(after.item_box(12).unwrap().top, 206.);
        assert_eq!(handle.scroll.offset().y, gpui::px(-214.));
        assert_eq!(after.item_at((18., 214.)), Some(12));
        assert_eq!(after.reveal(12, (0., 214.)).1, 206.);
    }

    #[test]
    fn tiles_share_hit_height_but_keep_their_own_label_and_metadata_lines() {
        let entries = (0..9)
            .map(|i| {
                let path = if i < 5 {
                    format!("{i} Folder")
                } else if i == 5 {
                    "Test.txt".into()
                } else {
                    format!("{i:04} Folder item with a long name (Notes for design review).txt")
                };
                crate::listing::Record::file(path.into(), i < 5, None, None, false)
            })
            .collect::<Vec<_>>();
        for (scale, heights) in [(1., [52., 52., 52.]), (2., [52., 55., 54.])] {
            let mut flow = Flow::new(
                Metrics {
                    scale,
                    ..metrics(FolderView::Tiles, entries.len())
                },
                &Default::default(),
            );
            flow.measure_lines(
                0.,
                None,
                scale,
                &Captions {
                    entries: &entries[..],
                    extensions: true,
                    least_lines: 1,
                },
                &Default::default(),
            );
            for (index, entry) in entries.iter().enumerate() {
                let rect = flow.item_box(index).unwrap();
                assert_eq!(rect.bottom - rect.top, heights[index / 3]);
                assert_eq!(
                    flow.item_at((rect.left + 1., rect.bottom - 0.5)),
                    Some(index)
                );
                let wrap = flow.caption(index).unwrap();
                assert_eq!(wrap.lines(), if index >= 6 { 2 } else { 1 });
                if index >= 6 && scale == 2. {
                    assert_eq!(
                        &entry.name()[wrap.ranges(entry.name()).next().unwrap()],
                        format!("{index:04} Folder item with a long name")
                    );
                }
            }
        }
    }

    #[test]
    fn details_wheel_aligns_the_visible_edge_in_both_directions() {
        // At 96 DPI these are the first-row displacements measured after
        // two notches down and two back up, including both row boundaries.
        for (height, down, back) in [
            (473., 59., 60.),
            (475., 57., 60.),
            (476., 84., 88.),
            (485., 75., 88.),
            (494., 66., 88.),
            (499., 61., 88.),
            (500., 60., 60.),
            (514., 74., 88.),
        ] {
            let mut m = metrics(FolderView::Details, 20_000);
            // Heights in this capture exclude the gap under the header.
            m.height = height + column_header::row_gap(m.scale);
            let flow = Flow::new(m, &Grouping::default());
            let first = flow.scroll_rows(0., 3, true);
            let second = flow.scroll_rows(first, 3, true);
            let third = flow.scroll_rows(second, 3, false);
            assert_eq!(
                [first, second, third, flow.scroll_rows(third, 3, false)],
                [down, down + 84., back, 0.],
                "viewport {height}"
            );
        }
    }

    #[test]
    fn details_wheel_uses_the_header_edge_at_double_scale() {
        // Native 2200-wide client with both rails. At 1424 px another
        // complete line fits. The partial row above it is still painted.
        for (height, down, up) in [
            (1400., 68., 88.),
            (1422., 57., 60.),
            (1423., 56.5, 60.),
            (1424., 84., 88.),
        ] {
            let mut spec = metrics(FolderView::Details, 200);
            spec.scale = 2.;
            spec.height = (height - 272. - 50. - 34.) / 2. - column_header::height(2.);
            let flow = Flow::new(spec, &Grouping::default());
            let first = flow.scroll_rows(0., 3, true);
            let second = flow.scroll_rows(first, 3, true);
            assert_eq!(flow.item_box(0).unwrap().top, 3.);
            assert_eq!(
                (first, second, flow.scroll_rows(second, 3, false)),
                (down, down + 84., up),
                "client height {height}"
            );
        }
    }

    #[test]
    fn a_partial_grid_page_keeps_the_wheel_step_across_the_top_margin() {
        // Explorer with a three-line wheel and square pictures. At 200%,
        // half a point is one physical pixel.
        for (scale, height, first, second, back) in [
            (1., 473., 235., 586., 240.),
            (1., 474., 351., 702., 357.),
            (2., 354., 6., 124., 0.),
            (2., 354.5, 123.5, 359.5, 124.),
            (2., 471.5, 124.5, 360.5, 242.),
            (2., 472., 242., 596., 242.),
            (2., 478., 354., 708., 360.),
        ] {
            let flow = Flow::new(
                Metrics {
                    scale,
                    height,
                    ..metrics(FolderView::Large, 300)
                },
                &Default::default(),
            );
            let down = flow.scroll_rows(0., 3, true);
            let next = flow.scroll_rows(down, 3, true);
            assert_eq!(
                [down, next, flow.scroll_rows(next, 3, false)],
                [first, second, back],
                "scale {scale} height {height}"
            );
        }
    }

    #[test]
    fn short_pages_include_caption_and_tile_height_in_the_wheel_limit() {
        let entries = (1..=180)
            .map(|n| {
                crate::listing::Record::file(
                    format!("Study-{n:03}.png").into(),
                    false,
                    None,
                    None,
                    false,
                )
            })
            .collect::<Vec<_>>();
        for (mode, height, offset) in [
            (FolderView::Medium, 258., 6.),
            (FolderView::Medium, 258.5, 91.5),
            (FolderView::Medium, 344., 92.),
            (FolderView::Medium, 344.5, 177.5),
            (FolderView::Tiles, 236., 65.),
            (FolderView::Tiles, 236.5, 123.5),
        ] {
            let mut flow = Flow::new(
                Metrics {
                    scale: 2.,
                    height,
                    width: 695.,
                    ..metrics(mode, entries.len())
                },
                &Default::default(),
            );
            flow.measure_lines(
                0.,
                None,
                2.,
                &Captions {
                    entries: &entries[..],
                    extensions: true,
                    least_lines: 1,
                },
                &Default::default(),
            );
            assert_eq!(
                flow.scroll_rows(0., 3, true),
                offset,
                "{mode:?} height {height}"
            );
        }
    }

    #[test]
    fn page_navigation_respects_row_heights_and_partial_rows() {
        let mut m = metrics(FolderView::Medium, 600);
        m.height = 723.;
        m.scale = 2.;
        let entries = (0..600)
            .map(|i| {
                let name =
                    format!("{i:04} Folder item with a long name (Notes for design review).txt");
                crate::listing::Record::file(name.into(), false, None, None, false)
            })
            .collect::<Vec<_>>();
        let mut flow = Flow::new(m, &Default::default());
        flow.measure_lines(
            0.,
            None,
            2.,
            &Captions {
                entries: &entries[..],
                extensions: true,
                least_lines: 1,
            },
            &Default::default(),
        );
        assert_eq!(flow.columns(), 12);
        assert_eq!(flow.travel(None, Vertical(1)), Some(12));
        assert_eq!(flow.travel(Some(37), Page(1)), Some(61));
        assert_eq!(flow.travel(Some(61), Page(1)), Some(121));
        let y = flow.reveal(121, (0., 0.)).1;
        assert_eq!(flow.travel_from(Some(121), Page(-1), y), Some(61));
        assert_eq!(flow.travel_from(Some(61), Page(-1), y), Some(1));
        assert_eq!(flow.travel(Some(1), Page(-1)), Some(0));
        assert_eq!(flow.travel(Some(11), Horizontal(1)), Some(12));
        assert_eq!(flow.travel(Some(12), Horizontal(-1)), Some(11));
        assert_eq!(flow.scroll_rows(0., 3, true), 345.);
        assert_eq!(flow.scroll_rows(345., 3, true), 699.);
        assert_eq!(flow.scroll_rows(699., 3, false), 360.);
        assert_eq!(flow.scroll_rows(360., 3, false), 0.);
    }

    #[test]
    fn list_columns_measure_separately_and_scroll_whole_columns() {
        let mut m = metrics(FolderView::List, 87);
        m.height = 717.;
        m.scale = 2.;
        m.row_width = crate::folder_views::LIST_INSETS;
        let entries = (0..87)
            .map(|i| {
                let name = match i {
                    17 => "a very wide column ".repeat(15),
                    43 => "43Words with spaces to wrap in icons.txt".to_owned(),
                    _ => format!("{i:02}.txt"),
                };
                crate::listing::Record::file(name.into(), false, None, None, false)
            })
            .collect::<Vec<_>>();
        let handle = Handle::default();
        let flow = handle.measure(
            m,
            &Default::default(),
            None,
            None,
            Captions {
                entries: &entries[..],
                extensions: true,
                least_lines: 1,
            },
            |_| Vec::new(),
        );
        assert!(flow.across);
        assert_eq!(flow.rows(), 21);
        let columns = [0, 21, 42, 63, 84].map(|i| flow.item_box(i).unwrap());
        let widths = columns.map(|c| c.right - c.left);
        assert_eq!(widths[0], 800.);
        assert!(widths[2] > widths[1] && widths[2] < widths[0]);
        assert_eq!(widths[1], widths[3]);
        assert_eq!(widths[3], widths[4]);
        for pair in columns.windows(2) {
            assert_eq!(pair[1].left - pair[0].right, 10.);
            assert_eq!(flow.item_at((pair[0].right + 1., 9.)), None);
        }
        for i in 0..87 {
            let rect = flow.item_box(i).unwrap();
            assert_eq!(flow.item_at((rect.right - 1., rect.top + 1.)), Some(i));
        }
        assert_eq!(flow.travel(None, Page(1)), Some(21));
        assert_eq!(flow.travel(Some(21), Page(1)), Some(84));
        let x = flow.column_step(0., true);
        assert_eq!(x, columns[1].left);
        assert_eq!(flow.reveal(86, (0., 0.)).0, x);
        assert_eq!(flow.column_step(x, false), 0.);
        assert_eq!(flow.width - flow.viewport.0, columns[4].left);
    }

    #[test]
    fn remeasuring_near_the_end_keeps_the_last_row_visible() {
        let mut m = metrics(FolderView::Medium, 1200);
        m.scale = 2.;
        let entries = (0..1200)
            .map(|i| {
                let name = if i >= 1100 {
                    "a filename that takes a lot of space in the last rows.txt"
                } else {
                    "a.txt"
                };
                crate::listing::Record::file(name.into(), false, None, None, false)
            })
            .collect::<Vec<_>>();
        let mut flow = Flow::new(m, &Default::default());
        flow.measure_lines(
            0.,
            None,
            2.,
            &Captions {
                entries: &entries[..],
                extensions: true,
                least_lines: 1,
            },
            &Default::default(),
        );
        let y = flow.height - flow.viewport.1;
        let adjust = flow.measure_lines(
            y,
            None,
            2.,
            &Captions {
                entries: &entries[..],
                extensions: true,
                least_lines: 1,
            },
            &Default::default(),
        );
        let bottom = flow.item_box(1199).unwrap().bottom;
        assert!(adjust > 0.);
        assert_eq!(bottom - y - adjust, flow.viewport.1);
    }

    #[test]
    fn end_stops_at_the_last_detail_border() {
        for (count, compact, status) in [
            (12, false, false),
            (12, false, true),
            (17, true, false),
            (0, false, false),
        ] {
            let spec = Metrics {
                scale: 2.,
                compact,
                status,
                height: 236.,
                ..metrics(FolderView::Details, count)
            };
            let groups = Grouping::default();
            let layout = Flow::new(spec, &groups);
            let height = details_height(count, &groups, spec.scale, compact, status);
            assert_eq!(height, layout.height);
            if count == 0 {
                assert_eq!(height, 0.);
                continue;
            }
            assert_eq!(layout.item_box(count - 1).unwrap().bottom - 1., height);
            assert_eq!(layout.reveal(count - 1, (0., 0.)).1 + spec.height, height);
        }
    }

    /// As recorded from Explorer: a chosen row that falls below the edge does not pull the list.
    #[test]
    fn another_size_of_the_pane_leaves_the_list_where_it_is() {
        let entries = (0..120)
            .map(|i| {
                crate::listing::Record::file(format!("{i}.txt").into(), false, None, None, false)
            })
            .collect::<Vec<_>>();
        for mode in [FolderView::Details, FolderView::Medium, FolderView::Content] {
            let handle = Handle::default();
            let layout = |mode, height, cursor| {
                let flow = handle.measure(
                    Metrics {
                        height,
                        ..metrics(mode, 120)
                    },
                    &Grouping::default(),
                    None,
                    Some(cursor),
                    Captions {
                        entries: &entries[..],
                        extensions: true,
                        least_lines: 1,
                    },
                    |_| Vec::new(),
                );
                (flow, -f32::from(handle.scroll.offset().y))
            };
            let (flow, top) = layout(mode, 280., 0);
            assert_eq!(top, 0.);
            let last = (0..120)
                .rfind(|&i| flow.reveal(i, (0., 0.)).1 == 0.)
                .unwrap();
            assert_eq!(layout(mode, 140., last).1, 0.);
            handle
                .scroll
                .set_offset(gpui::point(gpui::px(0.), gpui::px(-20.)));
            assert_eq!(layout(mode, 280., last).1, 20.);
            assert_eq!(layout(mode, 140., last).1, 20.);
        }
    }

    /// As recorded from Explorer at 100%.
    #[test]
    fn compact_groups_keep_room_around_their_rows() {
        let one = |label: &str, items| Group {
            label: label.into(),
            items,
        };
        let mut groups = Grouping {
            groups: [one("One", 0..1), one("Two", 1..8), one("Three", 8..9)].into(),
            ..Default::default()
        };
        let headings = |flow: &Flow| {
            let tops = flow.sections.iter();
            tops.map(|s| s.heading.unwrap().top).collect::<Vec<_>>()
        };
        for (compact, tops) in [(true, [6., 59., 238.]), (false, [6., 61., 284.])] {
            let spec = Metrics {
                scale: 1.,
                compact,
                ..metrics(FolderView::Details, 9)
            };
            let flow = Flow::new(spec, &groups);
            assert_eq!(headings(&flow), tops);
            let height = details_height(9, &groups, 1., compact, false);
            assert_eq!(height, flow.height);
            let short = Flow::new(
                Metrics {
                    height: 100.,
                    ..spec
                },
                &groups,
            );
            assert_eq!(short.reveal(8, (0., 0.)).1 + 100., height);
        }
        groups.collapsed = [Arc::<str>::from("Two")].into();
        let spec = Metrics {
            scale: 1.,
            compact: true,
            ..metrics(FolderView::Details, 9)
        };
        let flow = Flow::new(spec, &groups);
        assert_eq!(headings(&flow), [6., 59., 89.]);
        assert_eq!(details_height(9, &groups, 1., true, false), flow.height);
    }

    #[test]
    fn band_selects_rows_it_crosses_but_not_past_their_end() {
        let layout = Flow::new(metrics(FolderView::Details, 10), &Grouping::default());
        let band = Rect::spanning((300., 90.), (700., 300.));
        assert_eq!(layout.touched(band), (3..=9).collect());
        let right = Rect::spanning((650., 0.), (800., 120.));
        assert!(layout.touched(right).is_empty());
        let below = Rect::spanning((10., 304.), (300., 400.));
        assert!(layout.touched(below).is_empty());
    }

    #[test]
    fn list_hit_testing_keeps_the_column_margin_and_row_gap_empty() {
        let layout = Flow::new(metrics(FolderView::List, 3), &Grouping::default());
        assert_eq!(layout.item_at((13., 10.)), None);
        assert_eq!(layout.item_at((14., 10.)), Some(0));
        assert_eq!(layout.item_at((146., 10.)), None);
        assert_eq!(layout.item_at((20., 32.)), None);
        assert_eq!(layout.item_at((20., 33.)), Some(1));
        assert!(
            layout
                .touched(Rect::spanning((150., 0.), (900., 90.)))
                .is_empty()
        );
    }

    #[test]
    fn grid_band_touches_cells_not_gaps() {
        let layout = Flow::new(metrics(FolderView::Medium, 20), &Grouping::default());
        let first = layout.item_box(0).unwrap();
        let second = layout.item_box(1).unwrap();
        assert!(second.left > first.right);
        let gap = Rect::spanning((first.right, 0.), (second.left, 100.));
        assert!(layout.touched(gap).is_empty());
        let across = Rect::spanning((first.right - 3., 4.), (second.left + 2., 8.));
        assert_eq!(layout.touched(across), [0, 1].into());
        assert_eq!(layout.item_at((20., 20.)), Some(0));
        assert_eq!(layout.item_at((first.right + 0.5, 20.)), None);
    }

    #[test]
    fn list_wraps_down_before_across_with_space_for_horizontal_scroll() {
        let mut spec = metrics(FolderView::List, 31);
        spec.height = 180.;
        spec.width = 300.;
        let layout = Flow::new(spec, &Grouping::default());
        assert!(layout.across);
        assert_eq!(layout.rows(), 4);
        assert_eq!(layout.columns(), 8);
        assert_eq!(layout.travel(Some(1), Horizontal(1)), Some(5));
        assert_eq!(layout.travel(Some(3), Vertical(1)), Some(4));
        assert_eq!(layout.travel(Some(24), Page(1)), Some(28));
        assert_eq!(layout.travel(Some(27), Horizontal(1)), Some(30));
        assert_eq!(
            layout.reveal(30, (0., 0.)).0,
            layout.item_box(24).unwrap().left
        );
        assert_eq!(
            layout.column_step(layout.reveal(30, (0., 0.)).0, true),
            layout.width - spec.width
        );
        assert_eq!(
            layout.touched(Rect::at(158., 10., 3., 120.)),
            (4..8).collect()
        );
    }

    #[test]
    fn grid_moves_follow_painted_cells_and_partial_rows() {
        let mut m = metrics(FolderView::Small, 10);
        m.width = 4. * FolderView::Small.column_pitch() + 10.;
        let flow = Flow::new(m, &Default::default());
        assert_eq!(flow.columns(), 4);
        assert_eq!(flow.travel(Some(1), Vertical(1)), Some(5));
        assert_eq!(flow.travel(Some(6), Vertical(1)), Some(9));
        assert_eq!(flow.travel(Some(3), Horizontal(1)), Some(4));
        assert_eq!(flow.travel(Some(4), Horizontal(-1)), Some(3));
        m.count = 100;
        m.height = 3. * m.mode.row_height();
        m.width = 7. * FolderView::Small.column_pitch() + 10.;
        let flow = Flow::new(m, &Default::default());
        assert_eq!(flow.travel(Some(15), Page(1)), Some(29));
        assert_eq!(
            flow.travel_from(Some(36), Page(-1), 3. * m.mode.row_height()),
            Some(22)
        );
        let flow = Flow::new(metrics(FolderView::Details, 100), &Default::default());
        assert_eq!(flow.travel_from(Some(36), Page(-1), 28. * 27.), Some(27));
        let empty = Flow::new(metrics(FolderView::Details, 0), &Default::default());
        assert_eq!(empty.travel(None, First), None);
    }

    #[test]
    fn every_visible_file_can_be_hit_once_at_all_densities_and_views() {
        let grouping = Grouping {
            groups: vec![
                Group {
                    label: "One".into(),
                    items: 0..3,
                },
                Group {
                    label: "Two".into(),
                    items: 3..39,
                },
                Group {
                    label: "Three".into(),
                    items: 39..73,
                },
            ]
            .into(),
            collapsed: [Arc::<str>::from("Two")].into(),
            ..Default::default()
        };
        for mode in [
            FolderView::ExtraLarge,
            FolderView::Large,
            FolderView::Medium,
            FolderView::Small,
            FolderView::Tiles,
            FolderView::Details,
            FolderView::Content,
            FolderView::List,
        ] {
            for scale in [1., 1.25, 1.5, 1.75, 2.] {
                for compact in [false, true] {
                    let m = Metrics {
                        mode,
                        scale,
                        compact,
                        ..metrics(mode, 73)
                    };
                    let flow = Flow::new(m, &grouping);
                    let mut indices = Vec::new();
                    flow.visit(Rect::at(0., 0., flow.width, flow.height), |cell| {
                        let r = cell.rect;
                        let p = ((r.left + r.right) * 0.5, (r.top + r.bottom) * 0.5);
                        match cell.body {
                            Body::File { index } => {
                                assert_eq!(flow.item_box(index), Some(r));
                                assert_eq!(flow.item_at(p), Some(index));
                                indices.push(index);
                            }
                            Body::Heading(_) => {
                                assert!(flow.is_heading(p));
                                assert_eq!(flow.item_at(p), None);
                            }
                        }
                    });
                    assert_eq!(indices, (0..3).chain(39..73).collect::<Vec<_>>());
                    assert!(flow.item_box(30).is_none());
                    assert_eq!(flow.travel(None, First), Some(0));
                    assert_eq!(flow.travel(None, Last), Some(72));
                    let next = if flow.list() {
                        Horizontal(1)
                    } else {
                        Vertical(1)
                    };
                    assert!(flow.travel(Some(2), next).is_some_and(|index| index >= 39));
                }
            }
        }
    }

    #[test]
    fn huge_collections_create_only_visible_cells() {
        for mode in [FolderView::Details, FolderView::List] {
            let flow = Flow::new(metrics(mode, 500_000), &Default::default());
            assert_eq!(flow.sections.len(), 1);
            let offset = flow.reveal(411_234, (0., 0.));
            let area = Rect::at(offset.0, offset.1, flow.viewport.0, flow.viewport.1);
            let touched = flow.touched(area);
            assert!(touched.contains(&411_234));
            assert!(touched.len() <= 100);
        }
    }

    #[test]
    fn a_short_caption_does_not_own_the_whole_row_below_it() {
        let mut m = metrics(FolderView::Medium, 44);
        m.width = 990.;
        m.height = 600.;
        m.scale = 2.;
        let entries=(0..44).map(|i|{
            let name=match i{
                2=>"02Middle length.txt",
                17=>"17This is an unusually long file name testing the Explorer view wrapping very very long words",
                _=>"notes.txt",
            };
            crate::listing::Record::file(name.into(),false,None,None,false)
        }).collect::<Vec<_>>();
        let mut flow = Flow::new(m, &Default::default());
        flow.measure_lines(
            0.,
            None,
            2.,
            &Captions {
                entries: &entries[..],
                extensions: true,
                least_lines: 1,
            },
            &Default::default(),
        );
        assert_eq!(flow.columns(), 13);
        let first = flow.item_box(0).unwrap();
        let third = flow.item_box(2).unwrap();
        assert_eq!((first.bottom, third.bottom), (75., 91.));
        assert_eq!(flow.item_box(13).unwrap().top, 92.);
        assert_eq!(flow.item_box(26).unwrap().top, 210.);
        assert_eq!(flow.item_at((first.left + 5., 80.)), None);
        assert_eq!(flow.item_at((third.left + 5., 80.)), Some(2));
        assert_eq!(
            flow.touched(Rect::at(first.left, 81., third.right - first.left, 7.)),
            [2].into()
        );
        assert_eq!(flow.item_at((first.left + 5., 210.)), Some(26));
    }
}
