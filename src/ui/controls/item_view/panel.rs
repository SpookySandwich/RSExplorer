//! A virtual item grid, its scrolling axes, and the stationary edit layer.
//! Details scrolls a table and its column strip together. List advances
//! horizontally within the viewport. Other layouts advance vertically.
use crate::{
    folder_views::{FolderView, flow::Flow},
    scrollbar, virtual_panel,
};
use gpui::{
    AnyElement, App, Axis, Bounds, Div, ElementId, InteractiveElement, IntoElement, MouseMoveEvent,
    ParentElement, Pixels, ScrollHandle, Stateful, StatefulInteractiveElement, Styled, Window, div,
    px, transparent_black,
};

pub(crate) const PADDING: f32 = 5.;

pub(crate) fn inset(mode: FolderView) -> f32 {
    if matches!(mode, FolderView::Content | FolderView::List) {
        0.
    } else {
        PADDING
    }
}

/// What a group's heading covers of the space around the items, before and after them.
pub(crate) fn overhang(mode: FolderView) -> (f32, f32) {
    match mode {
        FolderView::Content | FolderView::List => (0., 0.),
        FolderView::Details => (PADDING, END_MARGIN),
        _ => (PADDING, PADDING),
    }
}

/// Align the next layout to the intrinsic heights already supplied for
/// the visible files. Headings do not consume images. File overlays and
/// badges are outside this stream.
pub(crate) fn thumbnails(
    handle: &crate::folder_views::flow::Handle,
    revision: u64,
    cells: &[crate::folder_views::flow::Cell],
    heights: impl Iterator<Item = Option<u16>>,
    window: &Window,
) {
    use crate::folder_views::flow::Body;
    let files = cells.iter().filter_map(|c| match c.body {
        Body::File { index } => Some(index),
        Body::Heading(_) => None,
    });
    if handle.thumbnails(
        revision,
        files
            .zip(heights)
            .filter_map(|(index, h)| Some((index, h?))),
    ) {
        window.on_next_frame(|window, _| window.refresh());
    }
}

/// `place` is the row and the column of the item, in a view that has both.
/// The cells of a table have a place of their own.
pub(crate) fn row(
    id: ElementId,
    place: Option<(usize, usize)>,
    width: f32,
    height: f32,
) -> Stateful<Div> {
    let row = div()
        .id(id)
        .relative()
        .flex()
        .w(px(width))
        .h(px(height))
        .border_1()
        .border_color(transparent_black());
    match place {
        Some((line, column)) => row.aria_row_index(line).aria_column_index(column),
        None => row,
    }
}

/// The pane is the list, for a table together with the headings in it. `columns`
/// is how many a table has.
pub(crate) fn list(
    pane: Stateful<Div>,
    (count, selected): (usize, usize),
    columns: Option<usize>,
    handle: &crate::folder_views::flow::Handle,
) -> Stateful<Div> {
    use crate::locale::{Text, tr};
    let handle = handle.clone();
    super::access::grid(pane, tr(Text::ItemsView), (count, selected), move || {
        columns
            .map(|columns| (count, columns))
            .or_else(|| handle.flow()?.extent())
    })
}

/// Position relative to the outside of the row, including its transparent
/// border. Details starts before the selection rectangle's leading edge.
fn check_origin(mode: FolderView) -> (f32, f32) {
    if mode == FolderView::Details {
        (11., 1.5)
    } else if mode == FolderView::Content {
        (2., 0.5)
    } else {
        (2., 0.)
    }
}

pub(crate) fn check_slot(mode: FolderView, check: Stateful<Div>) -> Div {
    let (x, bias) = check_origin(mode);
    let host = div().absolute().left(px(x - 1.)).flex().child(check);
    if mode.spreads() {
        host.top(px(-1.))
    } else {
        host.top(px(bias)).bottom(px(-bias)).items_center()
    }
}

pub(crate) fn hits_check(mode: FolderView, height: f32, x: f32, y: f32) -> bool {
    let (left, bias) = check_origin(mode);
    let size = crate::check_box::WIDTH;
    let top = if mode.spreads() {
        0.
    } else {
        (height - size) / 2. + bias
    };
    (left..left + size).contains(&x) && (top..top + size).contains(&y)
}

pub(crate) struct Panel {
    pub id: &'static str,
    pub bounds: Bounds<Pixels>,
    pub scroll: ScrollHandle,
    pub marquee: AnyElement,
    pub editor: Option<AnyElement>,
}

impl Panel {
    pub fn render(
        self,
        flow: Flow,
        drag: impl Fn(&MouseMoveEvent, &mut Window, &mut App) + 'static,
        visible: impl FnOnce(
            &Flow,
            Bounds<Pixels>,
            &mut Window,
            &mut App,
        ) -> Vec<(Bounds<Pixels>, AnyElement)>
        + 'static,
    ) -> AnyElement {
        let Self {
            id,
            bounds,
            scroll,
            marquee,
            editor,
        } = self;
        let columns = flow.across.then(|| std::rc::Rc::new(flow.clone()));
        let list = flow.list();
        // The items keep their place. Only what is cut off moves out, for the headings.
        let (before, after) = flow.overhang();
        let frame =
            virtual_panel::visible(px(flow.width), px(flow.height), move |area, window, cx| {
                visible(&flow, area, window, cx)
            });
        let scroller = div()
            .id(id)
            .on_mouse_move(drag)
            .flex()
            .h_full()
            .w(bounds.size.width + px(before + after))
            .ml(px(-before))
            .pl(px(before))
            .pr(px(after))
            .min_h_0()
            .min_w_0()
            .scrollbar_width(px(0.))
            .track_scroll(&scroll)
            .child(frame);
        let scroller = if list {
            scroller.overflow_x_scroll()
        } else {
            scroller.overflow_y_scroll().restrict_scroll_to_axis()
        };
        let body = div()
            .flex()
            .flex_col()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(scroller)
            .child(marquee)
            .children(editor);
        let mut panel = div()
            .flex()
            .flex_col()
            .w(bounds.size.width)
            .h(bounds.size.height)
            .child(body);
        if let Some(columns) = columns {
            panel = panel.child(
                div()
                    .relative()
                    .flex_none()
                    .h(px(scrollbar::BAND))
                    .child(scrollbar::items(&scroll, Axis::Horizontal, columns)),
            );
        }
        panel.into_any_element()
    }
}

pub(crate) struct Table {
    pub columns: f32,
    pub rows: f32,
    pub horizontal: ScrollHandle,
}

// The first column already excludes the selection inset. The last column
// can be scrolled clear of the divider with a margin on its trailing side.
const END_MARGIN: f32 = 2. * PADDING;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rails {
    across: bool,
    down: bool,
}

impl Rails {
    /// Resolve both axes together. Either rail can force the other one,
    /// but start with the unobstructed pane on every resize.
    fn fit(width: f32, height: f32, columns: f32, table: f32) -> Self {
        let content = columns + PADDING + END_MARGIN;
        let down = table > height;
        let across = content > width - if down { scrollbar::BAND } else { 0. };
        let down = down || across && table > height - scrollbar::BAND;
        Self { across, down }
    }
}

impl Table {
    fn render(self, body: Div, bounds: Bounds<Pixels>, scale: f32) -> AnyElement {
        let width = f32::from(bounds.size.width);
        let height = self.rows + crate::column_header::height(scale);
        let rails = Rails::fit(width, bounds.size.height.into(), self.columns, height);
        let gutter = if rails.down { scrollbar::BAND } else { 0. };
        let page = (width - gutter).max(0.);
        let extent = self.columns + PADDING + END_MARGIN;
        // Scroll the leading inset with the cells. The track and the keyboard
        // see the full page, up to the vertical rail. Keep the handle mounted
        // when everything fits so growing the window clears stale offsets.
        let content = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(extent.max(page)))
            .h_full()
            .pl(px(PADDING))
            .pr(px(END_MARGIN))
            .child(body);
        let scroller = div()
            .id("columns-scroll")
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .w(px(page))
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .scrollbar_width(px(0.))
            .track_scroll(&self.horizontal)
            .child(content);
        let mut table = div()
            .flex()
            .flex_col()
            .w(bounds.size.width)
            .h(bounds.size.height)
            .child(scroller);
        if rails.across {
            table = table.child(
                div()
                    .relative()
                    .flex_none()
                    .w(px(page))
                    .h(px(scrollbar::BAND))
                    .child(scrollbar::columns(&self.horizontal)),
            );
        }
        table.into_any_element()
    }
}

/// Header focus, property focus, and rename use the same coordinate system.
/// The leading inset is part of the first column's width.
pub(crate) fn reveal_column(
    horizontal: &ScrollHandle,
    column: usize,
    widths: impl Iterator<Item = f32>,
) {
    let page = f32::from(horizontal.bounds().size.width);
    let mut offset = horizontal.offset();
    let start = -f32::from(offset.x);
    let Some(next) = column_offset(column, widths, page, start) else {
        return;
    };
    if next != start {
        offset.x = px(-next);
        horizontal.set_offset(offset);
    }
}

fn column_offset(
    column: usize,
    mut widths: impl Iterator<Item = f32>,
    page: f32,
    start: f32,
) -> Option<f32> {
    if page <= 0. {
        return None;
    }
    if column == 0 {
        return Some(0.);
    }
    let left = PADDING + widths.by_ref().take(column).sum::<f32>();
    let width = widths.next()?;
    let room = (page - width).max(0.);
    Some(start.clamp((left - room).max(0.), left))
}

pub(crate) fn mount(
    pane: Stateful<Div>,
    body: Div,
    mode: FolderView,
    table: Option<Table>,
    vertical: Option<&crate::folder_views::flow::Handle>,
) -> Stateful<Div> {
    let mut pane = pane.relative();
    if let Some(table) = table {
        pane = pane.child(virtual_panel::measured(move |bounds, window, _| {
            table.render(body, bounds, window.scale_factor())
        }));
    } else {
        pane = pane.px(px(inset(mode))).child(body);
    }
    if mode != FolderView::List
        && let Some(handle) = vertical
    {
        let list = std::rc::Rc::new(handle.clone());
        pane = pane.child(scrollbar::items(&handle.scroll, Axis::Vertical, list));
    }
    pane
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_rails_resolve_both_axes_from_the_unobstructed_pane() {
        // 200% captures. All dimensions here are logical pixels.
        let tall = |w| Rails::fit(w, 539., 611., 5628.);
        let short = |w, h| Rails::fit(w, h, 688., 364.);
        for (rails, expected) in [
            (tall(643.), (false, true)),
            (tall(642.5), (true, true)),
            (short(703., 539.), (false, false)),
            (short(702.5, 539.), (true, false)),
            (short(303., 381.), (true, false)),
            (short(303., 380.5), (true, true)),
            (short(703., 370.), (false, false)),
        ] {
            assert_eq!((rails.across, rails.down), expected);
        }
    }

    #[test]
    fn moving_across_properties_reveals_whole_cells_without_trailing_margin() {
        let mut offset = 0.;
        for (column, expected) in [
            (1, 130.),
            (2, 250.),
            (3, 330.),
            (2, 330.),
            (1, 272.),
            (0, 0.),
        ] {
            offset =
                column_offset(column, [267., 144., 120., 80.].into_iter(), 286., offset).unwrap();
            assert_eq!(offset, expected);
        }
        assert_eq!(
            column_offset(1, [267., 144.].into_iter(), 100., 15.),
            Some(272.)
        );
        assert_eq!(column_offset(2, [267., 144.].into_iter(), 200., 15.), None);
    }
}
