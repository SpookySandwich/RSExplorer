//! Special folders provide names, properties and commands. The same
//! measured grid as a directory owns geometry, scrolling and hit testing.
use crate::locale::Text;
mod fields;
mod filter;
mod fit;
use super::items::{self, Collection};
use crate::{
    app::Selected,
    column_header, context_menu, dragdrop,
    fluent::Theme,
    folder_views::{
        self, FolderView,
        flow::{Body, Flow, Handle, Labels, Metrics, Rect, TileKind},
    },
    inline_editor,
    item_view::{
        self, Caption, ContentField, Meter, access::Property as Said, columns as cells, panel,
    },
    listing::groups::Grouping,
    marquee,
    shell_icons::{IconKey, ShellIcons},
    virtual_panel,
};
pub(crate) use fields::{Arrangement, Field as PlaceField, Opening, Row, Usual, rearrange};
pub(crate) use filter::{Choices, FilterRow, choices};
use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, FocusHandle, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, Point, Render, Role, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, div, point, px, rgb, size,
};
use std::{borrow::Cow, cell::Cell, collections::BTreeSet};

/// The Shell's default widths are expressed in character units. The
/// leading margin is included in the first column.
fn widths(chars: impl Iterator<Item = u16>, scale: f32) -> Vec<f32> {
    chars
        .enumerate()
        .map(|(i, n)| column_header::width(n, scale) - if i == 0 { panel::PADDING } else { 0. })
        .collect()
}

pub(crate) const FILTER_EMPTY: Text = Text::NoSearchMatch;
pub(crate) fn status(message: impl Into<SharedString>, theme: Theme) -> AnyElement {
    status_in(message, theme.empty_text(), theme)
}

pub(crate) fn status_in(message: impl Into<SharedString>, ink: u32, theme: Theme) -> AnyElement {
    let message = message.into();
    // As wide as it is, however narrow the pane.
    const WIDEST: f32 = 4000.;
    div()
        .id("grid-status")
        .role(Role::Status)
        .aria_label(message.clone())
        .flex_none()
        .flex()
        .justify_center()
        .pt(px(15.))
        .overflow_hidden()
        .child(crate::list_text::label(message, WIDEST, ink, theme.surface))
        .into_any_element()
}

#[derive(Clone, Default)]
pub(crate) struct Layout(Vec<Field>);

#[derive(Clone)]
struct Field {
    key: usize,
    width: f32,
    hidden: bool,
    resized: bool,
}

impl Layout {
    fn sync(&mut self, defaults: &[f32], shown: impl Fn(usize) -> bool) {
        self.0.retain(|field| field.key < defaults.len());
        for (key, &width) in defaults.iter().enumerate() {
            if let Some(slot) = self.0.iter_mut().find(|slot| slot.key == key) {
                if !slot.resized {
                    slot.width = width;
                }
            } else {
                self.0.push(Field {
                    key,
                    width,
                    hidden: !shown(key),
                    resized: false,
                });
            }
        }
    }
    pub(crate) fn columns(&self) -> impl Iterator<Item = (usize, f32)> + '_ {
        self.0
            .iter()
            .filter(|c| !c.hidden)
            .map(|c| (c.key, c.width))
    }
    fn resize(&mut self, key: usize, width: f32) {
        if width.is_finite()
            && let Some(slot) = self.0.iter_mut().find(|slot| slot.key == key)
        {
            slot.resized = true;
            slot.width = column_header::custom_width(width, key == 0);
        }
    }
    fn toggle(&mut self, key: usize) {
        if key != 0
            && let Some(slot) = self.0.iter_mut().find(|slot| slot.key == key)
        {
            slot.hidden = !slot.hidden;
        }
    }
    fn reorder(&mut self, key: usize, to: usize, after: bool) {
        if key == 0 || key == to {
            return;
        }
        let find = |key| self.0.iter().position(|slot| slot.key == key);
        let (Some(from), Some(target)) = (find(key), find(to)) else {
            return;
        };
        let field = self.0.remove(from);
        let at = (target + usize::from(after)).saturating_sub(usize::from(from < target));
        self.0.insert(at.clamp(1, self.0.len()), field);
    }
}

#[derive(Default)]
pub(crate) struct Grid {
    pub handle: Handle,
    pub across: ScrollHandle,
    pub layout: Layout,
    pub groups: Grouping,
    pub filters: crate::listing::groups::Filters<usize>,
    reveal: Cell<Option<usize>>,
    enabled: bool,
}

impl Grid {
    pub fn active(&self) -> bool {
        self.enabled
    }
    pub fn reveal(&self, index: usize) {
        self.reveal.set(Some(index));
    }
    pub fn top(&self) {
        self.reveal.take();
        self.handle.scroll.set_offset(Default::default());
        self.across.set_offset(Default::default());
    }
    /// The same list in another view.
    pub fn change_view(&mut self, from: FolderView, to: FolderView) {
        if from == to {
            return;
        }
        self.reveal.take();
        self.handle = self.handle.for_view(from, to);
        self.across = ScrollHandle::default();
    }
    pub fn anchor(&self, index: usize) -> Option<Point<Pixels>> {
        if !self.active() {
            return None;
        }
        let flow = self.handle.flow()?;
        let rect = flow.item_box(index)?;
        let scroll = &self.handle.scroll;
        let at = scroll.bounds().origin + scroll.offset() + point(px(flow.overhang().0), px(0.));
        let anchor = at + point(px(rect.left + 24.), px((rect.top + rect.bottom) * 0.5));
        scroll.bounds().contains(&anchor).then_some(anchor)
    }
}

#[derive(Default)]
pub(crate) struct Info {
    pub fields: Vec<ContentField>,
    pub description: SharedString,
    pub meter: Option<Meter>,
}

/// A place that has its folder's own columns only has to put its rows in order.
pub(crate) trait Table: Collection + Render + Sized {
    fn widths(&self, scale: f32) -> Vec<f32> {
        self.items()
            .arrangement
            .as_ref()
            .map_or_else(Vec::new, |arrangement| {
                widths(
                    arrangement.fields.iter().map(|field| field.characters),
                    scale,
                )
            })
    }
    fn sorted(&self) -> (usize, bool) {
        self.items()
            .arrangement
            .as_ref()
            .map_or((0, false), |now| (now.sort.field, now.sort.descending))
    }
    fn sort_by(&mut self, field: usize, window: &mut Window, cx: &mut Context<Self>) {
        rearrange(self, &crate::app::Command::SetPageSort(field), window, cx);
    }
    /// The rows are to be put in the order and the groups the arrangement now says.
    fn arranged(&mut self, _cx: &mut Context<Self>) {}
    /// Other columns are shown than before.
    fn fields_changed(&mut self, _cx: &mut Context<Self>) {}
    fn choices(&self, field: usize, cx: &App) -> Choices;
    fn refilter(&mut self, cx: &mut Context<Self>);
    fn property(&self, index: usize, field: usize) -> Cow<'_, str>;
    fn align_end(&self, field: usize) -> bool {
        self.items().field(field).is_some_and(|field| field.right)
    }
    fn dimmed(&self, _index: usize, _cx: &App) -> bool {
        false
    }
    fn icon(&self, index: usize, points: f32, scale: f32) -> IconKey;
    fn kind(&self, _index: usize) -> TileKind {
        TileKind::Name
    }
    fn info(&self, _index: usize) -> Info {
        Default::default()
    }
    fn tooltip(&self, _index: usize) -> Option<String> {
        None
    }
    fn edit(&self, _index: usize, _cx: &App) -> Option<inline_editor::Anchor> {
        None
    }
    fn heading(
        &self,
        index: usize,
        view: &Entity<Self>,
        width: f32,
        window: &Window,
        _cx: &App,
    ) -> Option<AnyElement> {
        heading(self, index, view, width, window)
    }
}

fn heading<P: Table>(
    page: &P,
    index: usize,
    view: &Entity<P>,
    width: f32,
    window: &Window,
) -> Option<AnyElement> {
    let items = page.items();
    let group = items.grid.groups.groups.get(index)?;
    let revision = items.revision;
    let toggle = view.downgrade();
    let select = toggle.clone();
    let header = crate::group_header::Header {
        index,
        label: &group.label,
        expanded: !items.grid.groups.collapsed.contains(&group.label),
        state: items
            .selection
            .focus
            .state(index, items.focus.is_focused(window), true),
        list: items.mode == FolderView::List,
        width,
    };
    Some(header.render(
        window,
        Theme::for_window(window),
        move |window, cx| {
            let _ = toggle.update(cx, |page, cx| {
                let items = page.items_mut();
                if items.revision == revision {
                    items.toggle_group(index);
                    items.focus.focus(window, cx);
                    cx.notify();
                }
            });
        },
        move |event, window, cx| {
            cx.stop_propagation();
            let _ = select.update(cx, |page, cx| {
                let items = page.items_mut();
                if items.revision != revision {
                    return;
                }
                if event.click_count() >= 2 {
                    items.toggle_group(index);
                } else {
                    let mods = event.modifiers();
                    items.focus_group(index, mods.control, mods.shift, false);
                }
                items.focus.focus(window, cx);
                cx.notify();
            });
        },
    ))
}

impl<P: Table> Labels for P {
    fn label_at(&self, index: usize, _extensions: bool) -> Cow<'_, str> {
        self.label(index).into()
    }
    fn tile_kind(&self, index: usize) -> TileKind {
        self.kind(index)
    }
}

impl<P: Table> marquee::Source for P {
    fn revision(&self) -> u64 {
        self.items().revision
    }
    fn focus(&self) -> &FocusHandle {
        &self.items().focus
    }
    fn selection(&self) -> &Selected {
        &self.items().selection.selected
    }
    fn band(&mut self, selected: BTreeSet<usize>, anchor: Option<usize>, press: Option<usize>) {
        let selection = &mut self.items_mut().selection;
        selection.invalidate();
        selection.focus.item(false);
        selection.selected = selected.into();
        selection.anchor = anchor;
        selection.cursor = press.or(selection.cursor).or(anchor);
    }
    fn grabs(&self, flow: &Flow, index: usize, (mut x, y): (f32, f32), window: &Window) -> bool {
        if index >= self.len() {
            return false;
        }
        if flow.mode == FolderView::Details {
            let scale = window.scale_factor();
            if !cells::grabs_line(y, self.items().compact, scale) {
                return false;
            }
            for (field, width) in self.items().grid.layout.columns() {
                if x >= width {
                    x -= width;
                    continue;
                }
                if field == 0 {
                    return cells::grabs_name(x, self.items().checkboxes, self.label(index), scale);
                }
                return cells::grabs_field(
                    x,
                    width,
                    &self.property(index, field),
                    self.align_end(field),
                    scale,
                );
            }
            return false;
        }
        let info = if flow.mode == FolderView::Content {
            self.info(index)
        } else {
            Info::default()
        };
        flow.grabs_label(index, self.label(index), &info.fields, (x, y), window)
    }
}

/// The Windows property a column of a place shows.
fn property_id(items: &items::Items, field: usize) -> SharedString {
    items
        .field(field)
        .and_then(|field| field.name.as_deref())
        .map(|name| name.to_owned().into())
        .unwrap_or_default()
}

fn header<P: Table>(page: &P, window: &mut Window, cx: &mut Context<P>) -> AnyElement {
    let (sorted, descending) = page.sorted();
    let items = page.items();
    let unsorted = items.arrangement.as_ref().is_some_and(|now| now.unsorted);
    let grid = &items.grid;
    let opened = items
        .pane
        .read_with(cx, |app, _| app.context_menu.page_dropdown())
        .ok()
        .flatten();
    let fields = grid
        .layout
        .columns()
        .map(|(field, width)| column_header::Column {
            field,
            id: property_id(items, field),
            label: page
                .column_name(field)
                .unwrap_or_default()
                .to_owned()
                .into(),
            width,
            fixed: field == 0,
            sorted: (field == sorted && !unsorted).then_some(descending),
            filtered: grid.filters.active(field),
            open: opened == Some(field),
        })
        .collect();
    let checks = items
        .checkboxes
        .then(|| items.selection.checked(0..page.len()));
    let view = cx.weak_entity();
    let pane = items.pane.clone();
    let focus = items.focus.clone();
    items.headers.reveal(
        window,
        &grid.across,
        grid.layout.columns().map(|(_, width)| width),
    );
    column_header::strip(
        column_header::Strip {
            id: "page-header",
            context: "RSExplorerColumn",
            columns: fields,
            select_all: checks,
            compact: items.compact,
        },
        &items.headers,
        Theme::for_window(window),
        window,
        cx,
        move |event, window, cx| {
            use column_header::Event;
            if let Event::Filter(field, rect, keyboard) = event {
                let Ok((title, initial, source)) = view.read_with(cx, |page, cx| {
                    (
                        page.column_name(field).unwrap_or_default().to_owned(),
                        page.items().grid.filters.selected(field),
                        page.choices(field, cx),
                    )
                }) else {
                    return;
                };
                let _ = pane.update(cx, |app, cx| {
                    if app.focus_handle(cx) != focus {
                        return;
                    }
                    let target = context_menu::PageFilter {
                        field,
                        title: title.into(),
                        initial,
                        source,
                    };
                    context_menu::page_filter(app, target, rect, keyboard, window, cx);
                });
                return;
            }
            if let Event::Menu(request) = event {
                let more = view
                    .read_with(cx, |page, _| page.items().arrangement.is_some())
                    .unwrap_or(false);
                let Ok(columns) = view.read_with(cx, |page, _| {
                    let items = page.items();
                    items
                        .grid
                        .layout
                        .0
                        .iter()
                        .filter(|slot| {
                            !slot.hidden || items.field(slot.key).is_none_or(|f| f.offered)
                        })
                        .map(|slot| {
                            (
                                slot.key,
                                SharedString::from(
                                    page.column_name(slot.key).unwrap_or_default().to_owned(),
                                ),
                                !slot.hidden,
                            )
                        })
                        .collect()
                }) else {
                    return;
                };
                let view = view.clone();
                let _ = pane.update(cx, |app, cx| {
                    if app.focus_handle(cx) != focus {
                        return;
                    }
                    context_menu::page_fields(
                        app,
                        request,
                        columns,
                        more,
                        window,
                        cx,
                        move |action, window, cx| {
                            let _ = view.update(cx, |page, cx| {
                                match action {
                                    context_menu::PageColumnAction::Toggle(field) => {
                                        let items = page.items_mut();
                                        items.grid.layout.toggle(field);
                                        items.selection.focus.column = 0;
                                        if items.grid.filters.active(field) {
                                            filter::change(
                                                page,
                                                Some(field),
                                                Default::default(),
                                                cx,
                                            );
                                        }
                                        page.fields_changed(cx);
                                    }
                                    context_menu::PageColumnAction::Fit(field) => {
                                        fit::start(page, field, window)
                                    }
                                }
                                cx.notify();
                            });
                        },
                    );
                });
                return;
            }
            let _ = view.update(cx, |page, cx| {
                match event {
                    Event::Sort(field) => page.sort_by(field, window, cx),
                    Event::SelectAll(select) => {
                        let end = page.len();
                        let items = page.items_mut();
                        items.reset_input();
                        items.focus.focus(window, cx);
                        if select {
                            items.selection.check_range(0..end);
                        } else {
                            items.selection.clear();
                        }
                        page.changed(cx);
                    }
                    Event::Resize(key, width) => {
                        page.items_mut().selection.focus.column = 0;
                        let grid = &mut page.items_mut().grid;
                        grid.layout.resize(key, width);
                    }
                    Event::Fit(key) => fit::start(page, Some(key), window),
                    Event::Reorder(field, to, after) => {
                        let items = page.items_mut();
                        items.grid.layout.reorder(field, to, after);
                        items.selection.focus.column = 0;
                    }
                    Event::Menu(..) | Event::Filter(..) => return,
                }
                cx.notify();
            });
        },
    )
    .into_any_element()
}

fn visible<P: Table>(
    view: &Entity<P>,
    flow: &Flow,
    area: Bounds<Pixels>,
    theme: Theme,
    window: &mut Window,
    cx: &mut App,
) -> Vec<(Bounds<Pixels>, AnyElement)> {
    let mut visible = Vec::new();
    let mut keys = Vec::new();
    let page = view.read(cx);
    let scale = window.scale_factor();
    let mode = flow.mode;
    let edge = mode.icon_size(scale).unwrap_or(cells::ICON);
    let artwork = page.items().grid.handle.artwork(mode);
    flow.visit(
        Rect::at(
            area.left().into(),
            area.top().into(),
            area.size.width.into(),
            area.size.height.into(),
        ),
        |cell| {
            if let Body::File { index } = cell.body {
                if index >= page.len() {
                    return;
                }
                keys.push(page.icon(index, edge, scale).in_row(artwork));
            }
            visible.push(cell);
        },
    );
    let images = ShellIcons::items(&keys, window, cx);
    let page = view.read(cx);
    let items = page.items();
    if mode.spreads() {
        panel::thumbnails(
            &items.grid.handle,
            items.revision,
            &visible,
            images.iter().map(|image| image.slot_height()),
            window,
        );
    }
    let mut images = images.into_iter();
    let focus = items.focus.is_focused(window);
    let edges = item_view::access::Edges::for_view(
        flow,
        &visible,
        items.selection.cursor,
        window,
        |index| {
            let row = div().id(("page-cell", index)).size_full();
            items::accessible_item(row, page, index, view.downgrade(), window)
        },
    );
    edges.around(visible.into_iter().filter_map(|cell| {
        let rect = match cell.body {
            Body::Heading(_) => flow.heading_box(cell.rect),
            Body::File { .. } => cell.rect,
        };
        let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
        let bounds = Bounds::new(
            point(px(rect.left), px(rect.top)),
            size(px(width), px(height)),
        );
        let Body::File { index } = cell.body else {
            let Body::Heading(group) = cell.body else {
                unreachable!()
            };
            return Some((bounds, page.heading(group, view, width, window, cx)?));
        };
        let name = SharedString::from(page.label(index).to_owned());
        let selected = items.selection.selected.contains(&index);
        let editor = page.edit(index, cx);
        let editing = editor.is_some();
        let cursor = items.selection.cursor == Some(index);
        let field = if mode == FolderView::Details && cursor && focus && !editing {
            items.selection.focus.column
        } else {
            0
        };
        let property = if field > 0 {
            cells::focus(
                field,
                selected,
                items.grid.layout.columns().map(|(_, width)| (width, false)),
                window,
            )
        } else {
            None
        };
        let lifted = cursor && !editing && property.is_none();
        let row = panel::row(
            ("page-cell", index).into(),
            flow.place(index),
            width,
            height,
        );
        let row = item_view::access::focus(row, cursor && field == 0);
        let identity = crate::click::Row(view.entity_id(), items.revision, index);
        let (mut row, theme) = item_view::RowState {
            mode,
            compact: items.compact,
            selected,
            cursor: lifted,
            active: focus || editing,
            last: flow.ends_group(index),
            held: page
                .target(index)
                .and_then(|target| target.takes_drops())
                .is_some_and(|path| dragdrop::held_over(path, true, cx)),
        }
        .apply(row, view.downgrade(), identity, theme, window, cx);
        let glyph = crate::item_icon::item_icon(
            images.next()?.ready(),
            None,
            edge,
            scale,
            page.dimmed(index, cx),
        );
        let caption = Caption {
            status: None,
            matches: Vec::new(),
            text: name,
            editor,
        };
        if mode == FolderView::Details {
            let mut columns = items.grid.layout.columns();
            let said = |slot: usize, key: usize| {
                let label = page.column_name(key).unwrap_or_default().to_owned();
                Said::new(label, property_id(items, key), window)
                    .map(|said| said.at(index, slot, items.compact))
            };
            let (key, width) = columns.next()?;
            row = row.child(cells::name(
                said(0, key),
                width,
                items.checkboxes,
                caption,
                cells::icon(glyph, scale),
                theme,
            ));
            for (i, (key, width)) in columns.enumerate() {
                let label = page.property(index, key);
                let cell = cells::metadata(
                    i + 1,
                    said(i + 1, key),
                    width,
                    label.into_owned().into(),
                    page.align_end(key),
                    theme,
                );
                row = row.child(item_view::access::focus(cell, field == i + 1));
            }
        } else {
            let info = if matches!(mode, FolderView::Tiles | FolderView::Content) {
                page.info(index)
            } else {
                Info::default()
            };
            row = item_view::Item {
                caption,
                glyph,
                width,
                height,
                wrap: flow.caption(index),
                field_kind: page.kind(index),
                description: info.description,
                fields: &info.fields,
                checks: items.checkboxes,
                status_slot: flow.status,
                meter: info.meter,
            }
            .render(row, mode, theme, window);
        }
        row = row.children(property);
        if !editing && let Some(tooltip) = page.tooltip(index) {
            row = row.tooltip(move |_, cx| crate::view::tooltip(&tooltip, "", cx));
        }
        Some((
            bounds,
            items::item(row, view.downgrade(), index, page, theme, window, cx),
        ))
    }))
}

pub(crate) fn render<P: Table>(
    page: &mut P,
    status: Option<AnyElement>,
    window: &mut Window,
    cx: &mut Context<P>,
) -> Stateful<Div> {
    let theme = Theme::for_window(window);
    let scale = window.scale_factor();
    page.items_mut().layout(window, cx);
    let defaults = page.widths(scale);
    let items = page.items_mut();
    items.grid.enabled = true;
    let fields = items.arrangement.as_ref().map(|now| now.fields.clone());
    items.grid.layout.sync(&defaults, |key| {
        fields.as_ref().is_none_or(|fields| fields[key].shown)
    });
    if items.mode != FolderView::Details
        || items.selection.focus.column >= items.grid.layout.columns().count()
    {
        items.selection.focus.column = 0;
    }
    super::history::finish(page, cx);
    let items = page.items();
    let grid = &items.grid;
    let mode = items.mode;
    let table = mode == FolderView::Details;
    let pane = div()
        .id("page-grid")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .overflow_hidden()
        .bg(rgb(theme.surface))
        .text_color(rgb(theme.text))
        .text_size(px(12.))
        .on_mouse_down(MouseButton::Right, cx.listener(items::background_press))
        .on_click(cx.listener(items::clear));
    let mut body = div().flex().flex_col().flex_1().min_w_0().min_h_0();
    let columns = if table {
        body = body.child(header(page, window, cx));
        grid.layout.columns().map(|(_, width)| width).sum()
    } else {
        if mode == FolderView::List {
            body = body.pt(px(folder_views::GRID_TOP));
        }
        0.
    };
    body = body.children(status);
    let view = cx.entity();
    // Until it is known how the place was left, any way of showing it is a guess.
    let count = if items.unopened { 0 } else { page.len() };
    let pane = panel::list(
        pane,
        (count, items.selection.selected.len()),
        table.then(|| grid.layout.columns().count()),
        &grid.handle,
    );
    let handle = grid.handle.clone();
    let viewport = virtual_panel::measured(move |bounds, _, cx| {
        let page = view.read(cx);
        let items = page.items();
        let grid = &items.grid;
        let metrics = Metrics {
            revision: items.revision,
            properties: 0,
            mode,
            scale,
            compact: items.compact,
            checks: items.checkboxes,
            // Shell pages have no sync-state column.
            status: false,
            width: bounds.size.width.into(),
            height: bounds.size.height.into(),
            count,
            row_width: if mode == FolderView::List {
                folder_views::list_insets(items.checkboxes)
            } else {
                columns
            },
        };
        let flow = handle.measure(
            metrics,
            &grid.groups,
            grid.reveal.take(),
            items.selection.cursor,
            crate::folder_views::flow::Captions {
                entries: page,
                extensions: items.extensions,
                least_lines: 1,
            },
            |edge| {
                ShellIcons::cached_heights(
                    count,
                    |index| page.icon(index, edge, scale).in_row(handle.artwork(mode)),
                    cx,
                )
            },
        );
        let scroll = handle.scroll.clone();
        let marquee = marquee::layer(view.downgrade(), scroll.clone(), flow.clone());
        let editor = items
            .pane
            .read_with(cx, |app, _| app.rename_overlay())
            .ok()
            .flatten();
        let drag = dragdrop::edge_scroll(view.entity_id(), &scroll, flow.list(), None);
        panel::Panel {
            id: "page-view",
            bounds,
            scroll,
            marquee,
            editor,
        }
        .render(flow, drag, move |flow, area, window, cx| {
            visible(&view, flow, area, theme, window, cx)
        })
    });
    panel::mount(
        pane,
        body.child(viewport),
        mode,
        table.then(|| panel::Table {
            columns,
            rows: folder_views::flow::details_height(
                count,
                &grid.groups,
                scale,
                items.compact,
                false,
            ),
            horizontal: grid.across.clone(),
        }),
        Some(&grid.handle),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn custom_columns_follow_keys_across_refresh_and_reorder() {
        let mut layout = Layout::default();
        let widths = [175., 225., 144., 144.];
        layout.sync(&widths, |_| true);
        layout.resize(2, 131.);
        layout.reorder(2, 1, false);
        layout.toggle(1);
        layout.toggle(0);
        layout.sync(&widths, |_| true);
        assert_eq!(
            layout.columns().collect::<Vec<_>>(),
            [(0, 175.), (2, 131.), (3, 144.)]
        );
        layout.sync(&[155., 200., 123., 124.], |_| true);
        assert_eq!(
            layout.columns().collect::<Vec<_>>(),
            [(0, 155.), (2, 131.), (3, 124.)]
        );
        layout.toggle(1);
        layout.reorder(1, 3, true);
        assert_eq!(layout.columns().last(), Some((1, 200.)));
    }
}
