use crate::locale::{Text, tr, trf};
use std::{path::Path, sync::Arc, time::SystemTime};

use gpui::{
    AnyElement, App, Context, Div, ElementId, InteractiveElement, IntoElement, MouseButton,
    MouseMoveEvent, ParentElement, Pixels, SharedString, Stateful, StatefulInteractiveElement,
    Styled, WeakEntity, Window, div, img, px, rgb,
};
use windows::{
    Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        Globalization::{DATE_SHORTDATE, GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTimeEx},
    },
    core::PCWSTR,
};

use crate::{
    app::{Command, RSExplorer},
    check_box::{self, check_box},
    context_menu, dragdrop,
    fluent::Theme,
    folder_views::{self, FolderView, GRID_TOP},
    item_view::{self, Caption, access::Property as Said, columns as cells, panel},
    listing::SortColumn,
    marquee,
    shell::archive::Format,
    shell_icons::{IconKey, IconState, ShellIcons},
};

const ROW_ICON_SIZE: f32 = cells::ICON;
const STATUS_ICON_SIZE: f32 = cells::STATUS_ICON;
/// The item pane's own padding at its left and right edges.
pub(crate) use panel::PADDING as PANE_PADDING;

pub(crate) fn render(
    app: &mut RSExplorer,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
    mode: FolderView,
) -> impl IntoElement {
    let count = app.entries.len();
    let theme = Theme::for_window(window);
    let search = app.search_query().is_some();
    let list_id = match mode {
        FolderView::List => "list-rows",
        FolderView::Details if search => "search-rows",
        FolderView::Details => "details-rows",
        FolderView::Tiles => "tile-rows",
        FolderView::Content => "content-rows",
        _ => "icon-rows",
    };
    // A folder has a keyboard destination before it has a visible cursor, also after going
    // to it. Once used, the outline survives a mouse move or deselection.
    // Accessibility, Enter and Shift ranges always see the logical cursor.
    app.list_cues |= !app.selected.is_empty();
    let key_context = "RSExplorerList";

    let pane = div()
        .id("details")
        .key_context(key_context)
        .track_focus(&app.list_focus)
        .size_full()
        .min_h(px(0.))
        .min_w(px(0.))
        .flex()
        .flex_col()
        .overflow_hidden()
        // Content rows run from the grid margin to the pane edge, including metadata.
        .bg(rgb(theme.surface))
        .text_color(rgb(theme.text))
        .text_size(px(12.));
    // Keep the header and every row inside the same horizontal viewport. Only the
    // rows move vertically, and both scroll rails stay attached to the viewport.
    let table = mode == FolderView::Details;
    let pane = panel::list(
        pane,
        (count, app.selected.len()),
        table.then(|| app.columns().count()),
        &app.details_scroll,
    );
    let columns = if table {
        app.table_width(window.scale_factor())
    } else {
        0.
    };
    let compact = app.layout.compact;
    // A Status column sets the row height even when scrolled out of view.
    let status = if mode == FolderView::Tiles {
        app.has_status
    } else {
        app.has_status && app.shows_column(SortColumn::Status)
    };
    let scale = window.scale_factor();
    let mut body = div().flex().flex_col().flex_1().min_h_0().min_w_0();
    if table {
        body = body.child(header(app, theme, window, cx));
    } else if mode == FolderView::List && count > 0 {
        // The horizontal list has no vertical scroll origin.
        body = body.pt(px(GRID_TOP));
    }
    let mut empty = None;

    if count == 0 {
        let has_error = !app.loading && app.committed_directory().is_none();
        let message = if has_error {
            tr(Text::NoItems)
        } else if !app.loading && !app.column_filters.empty() {
            tr(Text::NoSearchMatch)
        } else if search && app.search_loading() {
            // Explorer fills the page as it finds things, so an empty one is only worth a word
            // once the search has been running a while.
            if app.reading_slowly() {
                tr(Text::Searching)
            } else {
                ""
            }
        } else if search {
            tr(Text::NoSearchMatch)
        } else if app.loading {
            // Explorer leaves the list empty while it reads a folder. A line that showed for one
            // frame and then went would be a placeholder, so only a slow read says so.
            if app.reading_slowly() {
                tr(Text::WorkingOnIt)
            } else {
                ""
            }
        } else {
            tr(Text::PageIsEmpty)
        };
        // In the middle of the pane, however far the columns reach.
        let top = if table {
            crate::column_header::height(scale)
        } else {
            0.
        };
        empty = Some(
            div()
                .absolute()
                .top(px(top))
                .left_0()
                .right_0()
                .child(crate::page::grid::status(message, theme)),
        );
        body = body.child(div().flex_1());
    } else {
        let row_width = if mode == FolderView::List {
            folder_views::list_insets(app.layout.checkboxes)
        } else {
            columns
        };
        let view = cx.entity();
        let reveal = app.reveal.take();
        let handle = app.details_scroll.clone();
        let checks = app.layout.checkboxes;
        let revision = app.rows_revision;
        let properties = app.tile_revision();
        let viewport = crate::virtual_panel::measured(move |bounds, _, cx| {
            use folder_views::flow::Metrics;
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            let metrics = Metrics {
                revision,
                properties,
                mode,
                scale,
                compact,
                checks,
                status,
                width,
                height,
                row_width,
                count,
            };
            let app = view.read(cx);
            let flow = handle.measure(
                metrics,
                &app.grouping,
                reveal,
                app.cursor,
                folder_views::flow::Captions {
                    entries: &app.rows(),
                    extensions: app.show_file_extensions,
                    least_lines: if app.search_query().is_some() {
                        folder_views::flow::RESULT_LINES
                    } else {
                        1
                    },
                },
                |edge| {
                    ShellIcons::cached_heights(
                        count,
                        |index| {
                            IconKey::new(&app.entries[index], edge, scale)
                                .in_row(handle.artwork(mode))
                        },
                        cx,
                    )
                },
            );
            let scrolling = handle.scroll.clone();
            let marquee = marquee::layer(view.downgrade(), scrolling.clone(), flow.clone());
            let editor = app.rename_overlay();
            let edge_scroll =
                dragdrop::edge_scroll(view.entity_id(), &scrolling, mode == FolderView::List, None);
            panel::Panel {
                id: list_id,
                bounds,
                scroll: scrolling,
                marquee,
                editor,
            }
            .render(flow, edge_scroll, move |flow, area, window, cx| {
                visible_cells(&view, flow, area, theme, window, cx)
            })
        });
        body = body.child(viewport);
    }
    let pane = panel::mount(
        pane,
        body,
        mode,
        table.then(|| panel::Table {
            columns,
            rows: folder_views::flow::details_height(count, &app.grouping, scale, compact, status),
            horizontal: app.horizontal.clone(),
        }),
        (count > 0).then_some(&app.details_scroll),
    );
    let pane = context_menu::background(pane.children(empty), cx);
    if let Some(folder) = app.drop_destination() {
        dragdrop::background_target(pane, folder.to_path_buf(), cx.weak_entity())
    } else {
        pane
    }
}

pub(crate) fn zoom_gesture(view: WeakEntity<RSExplorer>) -> impl IntoElement {
    let pane = view.clone();
    gpui::canvas(
        move |bounds, window, cx| {
            // This hitbox covers the whole pane, including an empty folder
            // or the header above a horizontally scrolled Details view.
            if let Some(view) = pane.upgrade() {
                view.read(cx).context_menu.begin_pane(bounds);
            }
            window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal)
        },
        move |_, hitbox, window, _| {
            window.on_mouse_event(|event: &MouseMoveEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    crate::motion::pointer_moved(event.position, window, cx);
                }
            });
            window.on_mouse_event(move |event: &gpui::ScrollEvent, phase, window, cx| {
                if phase != gpui::DispatchPhase::Capture
                    || !hitbox.is_hovered_at(event.position, window)
                {
                    return;
                }
                crate::motion::scroll_at(event.position, window, cx);
                if !event.modifiers.control {
                    if let Some(app) = view.upgrade()
                        && app.read(cx).page.as_ref().map_or_else(
                            || app.read(cx).details_scroll.wheel(event.delta),
                            |page| page.wheel(event.delta, cx),
                        )
                    {
                        cx.stop_propagation();
                        window.refresh();
                    }
                    return;
                }
                let delta = event.delta.pixel_delta(px(16.)).y;
                if delta == px(0.) {
                    return;
                }
                cx.stop_propagation();
                let _ = view.update(cx, |app, cx| {
                    let current = app.current_view(cx);
                    let mode = current.zoom(delta > px(0.), window.scale_factor());
                    if mode != current {
                        app.dispatch(Command::SetFolderView(mode), window, cx);
                    }
                });
            });
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

fn header(
    app: &RSExplorer,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) -> impl IntoElement {
    use crate::column_header::{self, Column, Event};
    let scale = window.scale_factor();
    let columns = app
        .measured_columns(scale)
        .map(|(field, width)| Column {
            field,
            id: field.canonical().into(),
            label: app.field_label(field),
            width,
            fixed: false,
            sorted: (app.sort.column == field && !app.unsorted).then_some(app.sort.descending),
            filtered: app.column_filters.active(field),
            open: app.context_menu.folder_dropdown(field),
        })
        .collect();
    let check = app.layout.checkboxes.then(|| {
        let count = app.grouping.visible_count(app.entries.len());
        count > 0 && app.selected.len() == count
    });
    let view = cx.weak_entity();
    app.sections.headers.reveal(
        window,
        &app.horizontal,
        app.measured_columns(scale).map(|(_, width)| width),
    );
    column_header::strip(
        column_header::Strip {
            id: "details-header",
            context: "RSExplorerColumn",
            columns,
            select_all: check,
            compact: app.layout.compact,
        },
        &app.sections.headers,
        theme,
        window,
        cx,
        move |action, window, cx| {
            let _ = view.update(cx, |app, cx| match action {
                Event::Sort(field) => {
                    window.focus(&app.list_focus, cx);
                    app.dispatch(Command::Sort(field), window, cx);
                }
                Event::SelectAll(select) => {
                    window.focus(&app.list_focus, cx);
                    app.dispatch(
                        if select {
                            Command::SelectAll
                        } else {
                            Command::Deselect
                        },
                        window,
                        cx,
                    );
                }
                Event::Resize(field, width) => app.set_column_width(field, width, cx),
                Event::Fit(field) => app.fit_columns(Some(field), window, cx),
                Event::Reorder(field, to, after) => app.arrange_fields(field, to, after, cx),
                Event::Menu(request) => context_menu::columns(app, request, window, cx),
                Event::Filter(field, at, keyboard) => {
                    context_menu::filter(app, field, at, keyboard, window, cx)
                }
            });
        },
    )
}

pub(crate) fn default_width(field: SortColumn, scale: f32) -> f32 {
    use SortColumn::*;
    let chars = match field {
        Name => 34,
        Modified | Created | Accessed => 18,
        Kind | Dimensions | Authors | Tags => 15,
        Size | Status | Attributes => 10,
        Title | Folder => 25,
        Extension => 13,
        Property(index) => {
            crate::shell::properties::column(index).map_or(18, |column| column.characters)
        }
    };
    crate::column_header::width(chars, scale)
}

/// A click selects the entire row. Only a drag beginning on painted cell
/// contents should carry files. Resolve the hit from the live column order
/// and cached values on press, without measuring every cell on every frame.
pub(crate) fn grabs_detail(app: &RSExplorer, index: usize, mut x: f32, scale: f32) -> bool {
    for (slot, (field, width)) in app.measured_columns(scale).enumerate() {
        if x >= width {
            x -= width;
            continue;
        }
        let label = app.cell_label(index, field);
        let first = slot == 0;
        if first && cells::grabs_name(x, app.layout.checkboxes, "", scale) {
            return true;
        }
        if field == SortColumn::Status {
            let left = if first {
                cells::insets(true, app.layout.checkboxes) - cells::insets(false, false)
            } else {
                0.
            };
            return !label.is_empty() && x >= left && cells::grabs_glyph(x - left);
        }
        let right = app.right_aligned(field);
        if first && !right {
            return cells::grabs_name(x, app.layout.checkboxes, &label, scale);
        }
        return cells::grabs_field(x, width, &label, right, scale);
    }
    false
}

/// The icon and words Windows' property schema gives each System.StorageProviderState: the
/// artwork Explorer's Status column draws, from imageres.dll.
pub(crate) fn provider_status(state: u32) -> Option<(&'static str, &'static str)> {
    Some(match state {
        1 => (
            "%systemroot%\\system32\\imageres.dll,-1404",
            tr(Text::AvailableOnline),
        ),
        2 => (
            "%systemroot%\\system32\\imageres.dll,-1400",
            tr(Text::AvailableHere),
        ),
        3 => (
            "%systemroot%\\system32\\imageres.dll,-1405",
            tr(Text::AlwaysAvailable),
        ),
        4 | 5 | 10 => (
            "%systemroot%\\system32\\imageres.dll,-1401",
            tr(Text::SyncPending),
        ),
        6 => (
            "%systemroot%\\system32\\imageres.dll,-1401",
            tr(Text::Syncing),
        ),
        7 => (
            "%systemroot%\\system32\\imageres.dll,-1402",
            tr(Text::Error),
        ),
        8 => (
            "%systemroot%\\system32\\imageres.dll,-1403",
            tr(Text::Warning),
        ),
        _ => return None,
    })
}

fn visible_cells(
    view: &gpui::Entity<RSExplorer>,
    flow: &folder_views::flow::Flow,
    area: gpui::Bounds<Pixels>,
    theme: Theme,
    window: &mut Window,
    cx: &mut App,
) -> Vec<(gpui::Bounds<Pixels>, AnyElement)> {
    use folder_views::flow::{Body, Rect};
    use gpui::{Bounds, point, size};
    let mode = flow.mode;
    let mut cells = Vec::new();
    let mut keys = Vec::new();
    let mut files = Vec::new();
    let mut badge = None;
    let mut status_slots = std::collections::HashMap::new();
    let scale = window.scale_factor();
    let points = mode.icon_size(scale).unwrap_or(ROW_ICON_SIZE);
    let app = view.read(cx);
    let content = matches!(mode, FolderView::Content | FolderView::Tiles);
    let columns = if mode == FolderView::Details {
        VisibleColumns::new(
            app.measured_columns(scale),
            area.left().into(),
            area.right().into(),
        )
    } else {
        VisibleColumns::default()
    };
    let artwork = app.details_scroll.artwork(mode);
    let show_icons = mode != FolderView::Details || columns.first_visible();
    let status_in_view = columns.status || mode != FolderView::Details;
    let needs_status = app.needs_status();
    let row_status = needs_status
        && status_in_view
        && (mode.spreads() || mode == FolderView::Tiles || app.shows_column(SortColumn::Status));
    let read = (content || !columns.deferred.is_empty()) && app.wants_metadata();
    let mut metadata = Vec::new();
    let mut pending = Vec::new();
    // The status bar also needs the selection when the Status column is
    // hidden or scrolled away. Share the visible rows' one in-flight batch.
    // Ctrl+A on a large folder must never request the whole cloud tree.
    const MAX_SELECTED_STATUS: usize = 48;
    let selected_status = needs_status && app.selected.len() <= MAX_SELECTED_STATUS;
    if selected_status {
        pending.extend(
            app.selected
                .iter()
                .copied()
                .filter(|&i| app.entries.get(i).is_some_and(|item| item.sync_pending())),
        );
    }
    let rect = Rect::at(
        area.left().into(),
        area.top().into(),
        area.size.width.into(),
        area.size.height.into(),
    );
    flow.visit(rect, |cell| match cell.body {
        Body::Heading(_) => cells.push(cell),
        Body::File { index } => {
            let Some(entry) = app.entries.get(index) else {
                return;
            };
            if show_icons && entry.shortcut() && badge.is_none() {
                badge = Some(keys.len());
                keys.push(IconKey::shortcut_badge(points, scale));
            }
            let slot = show_icons.then(|| {
                keys.push(IconKey::new(entry, points, scale).in_row(artwork));
                keys.len() - 1
            });
            if read && !(mode == FolderView::Tiles && entry.is_dir) {
                metadata.push(index);
            }
            if row_status
                && entry.sync_pending()
                && !(selected_status && app.selected.contains(&index))
            {
                pending.push(index);
            }
            let status = if status_in_view {
                entry.sync_state().and_then(provider_status)
            } else {
                None
            };
            let status = status.map(|(resource, _)| {
                *status_slots.entry(resource).or_insert_with(|| {
                    keys.push(IconKey::resource(
                        resource,
                        crate::shell_icons::IconSize::new(STATUS_ICON_SIZE, scale),
                    ));
                    keys.len() - 1
                })
            });
            files.push((slot, status));
            cells.push(cell);
        }
    });
    // Once visible badges are ready, prepare one wheel step in the
    // direction of travel. This reads only sync state, never file contents.
    if row_status
        && mode == FolderView::Details
        && pending.is_empty()
        && app.source == crate::listing::Source::Disk
    {
        let up = app.details_scroll.moving_up(rect.top);
        pending.extend(
            flow.near_rows(rect, up)
                .into_iter()
                .filter(|&i| app.entries[i].sync_pending()),
        );
    }

    // Stay out of cloud, archive, network and search providers. Build keys
    // from the in-memory listing only. No row controls or filesystem probes.
    let mut ahead = Vec::new();
    if mode.spreads()
        && app.search_query().is_none()
        && app.source == crate::listing::Source::Disk
        && let Some(std::path::Component::Prefix(prefix)) = app.cwd.components().next()
        && matches!(
            prefix.kind(),
            std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
        )
    {
        let up = app.details_scroll.moving_up(rect.top);
        let limit = crate::shell_icons::IconSize::new(points, scale).ahead();
        ahead = flow
            .near_rows(rect, up)
            .into_iter()
            .filter_map(|i| IconKey::ahead(app.entries.get(i)?, points, scale, artwork))
            .take(limit)
            .collect();
    }
    if !metadata.is_empty() {
        view.update(cx, |app, cx| {
            if content {
                app.load_content(metadata, cx);
            } else {
                app.load_metadata(metadata, &columns.deferred, cx);
            }
        });
    }
    if !pending.is_empty() {
        view.update(cx, |app, cx| app.request_status(pending, cx));
    }
    let images = ShellIcons::grid(&keys, ahead, window, cx);
    let badge = badge
        .and_then(|i| images.get(i).cloned())
        .and_then(IconState::ready);
    let app = view.read(cx);
    if mode.spreads() {
        let heights = files
            .iter()
            .map(|(slot, _)| slot.and_then(|i| images.get(i)?.slot_height()));
        panel::thumbnails(
            &app.details_scroll,
            app.rows_revision,
            &cells,
            heights,
            window,
        );
    }
    let mut files = files.into_iter();
    let events = view.downgrade();
    let renderer = RowRenderer {
        menu_row: context_menu::keyboard_row(app),
        view: &events,
        app,
        window,
        cx,
        flow,
        columns: &columns,
        images: &images,
        badge,
        theme,
    };
    let revision = app.rows_revision;
    let edges = item_view::access::Edges::for_view(flow, &cells, app.cursor, window, |index| {
        let entry = &app.entries[index];
        let name = SharedString::from(entry.display_name(app.show_file_extensions).into_owned());
        let row = div()
            .id(ElementId::Path(Arc::from(entry.path.as_path())))
            .size_full();
        accessible_row(row, app, index, name, events.clone(), window, mode)
    });
    edges.around(cells.into_iter().filter_map(|cell| {
        let rect = match cell.body {
            Body::Heading(_) => flow.heading_box(cell.rect),
            Body::File { .. } => cell.rect,
        };
        let bounds = Bounds::new(
            point(px(rect.left), px(rect.top)),
            size(px(rect.right - rect.left), px(rect.bottom - rect.top)),
        );
        let element = match cell.body {
            Body::File { index } => {
                let (name, status) = files.next()?;
                renderer.file(index, rect, name, status)?
            }
            Body::Heading(index) => {
                let group = app.grouping.groups.get(index)?;
                let shown = !app.grouping.collapsed.contains(&group.label);
                let toggle = events.clone();
                let select = events.clone();
                crate::group_header::Header {
                    index,
                    label: &group.label,
                    expanded: shown,
                    list: mode == FolderView::List,
                    width: rect.right - rect.left,
                    state: app.item_focus.state(
                        index,
                        app.list_focus.is_focused(window),
                        app.list_cues,
                    ),
                }
                .render(
                    window,
                    theme,
                    move |window, cx| {
                        let _ = toggle.update(cx, |app, cx| {
                            if app.rows_revision == revision {
                                app.dispatch(Command::ToggleGroup(index), window, cx);
                            }
                        });
                    },
                    move |event, window, cx| {
                        cx.stop_propagation();
                        let _ = select.update(cx, |app, cx| {
                            if app.rows_revision != revision {
                                return;
                            }
                            let m = event.modifiers();
                            let command = if event.click_count() >= 2 {
                                Command::ToggleGroup(index)
                            } else {
                                Command::SelectGroup {
                                    index,
                                    ctrl: m.control,
                                    shift: m.shift,
                                }
                            };
                            app.dispatch(command, window, cx);
                        });
                    },
                )
            }
        };
        Some((bounds, element))
    }))
}

fn accessible_row(
    row: Stateful<Div>,
    app: &RSExplorer,
    index: usize,
    name: SharedString,
    accessible: WeakEntity<RSExplorer>,
    window: &Window,
    mode: FolderView,
) -> Stateful<Div> {
    let entry = item_view::access::Entry {
        index,
        count: app.entries.len(),
        name,
        selected: app.selected.contains(&index),
        blank: item_view::drawn_edges(mode, app.layout.compact, window.scale_factor()),
    };
    let rows_revision = app.rows_revision;
    item_view::access::item(row, entry, window, move |request, window, cx| {
        let _ = accessible.update(cx, |app, cx| {
            if app.rows_revision != rows_revision
                || app.page.is_some()
                || app.editor.is_some()
                || index >= app.entries.len()
                || app.grouping.is_hidden(index)
            {
                return;
            }
            if let Some(change) = request.change(app.selected.contains(&index)) {
                app.cancel_click_rename();
                window.focus(&app.list_focus, cx);
                app.change_selection(index, change, false);
            }
            if matches!(request, item_view::access::Request::Open) {
                app.dispatch(crate::app::open::Activation::Open.command(), window, cx);
            }
            app.reveal = Some(index);
            cx.notify();
        });
    })
}

/// Everything shared by the rows in this pass. A row gets its entry, label
/// wrapping, icon sizes and clipped columns from the same layout snapshot.
struct RowRenderer<'a> {
    menu_row: Option<usize>,
    view: &'a WeakEntity<RSExplorer>,
    app: &'a RSExplorer,
    window: &'a Window,
    cx: &'a App,
    flow: &'a folder_views::flow::Flow,
    columns: &'a VisibleColumns,
    images: &'a [IconState],
    badge: Option<Arc<gpui::RenderImage>>,
    theme: Theme,
}

struct DetailRow {
    height: f32,
    caption: Caption,
    icon: AnyElement,
    status: Option<IconState>,
}

impl RowRenderer<'_> {
    fn file(
        &self,
        index: usize,
        rect: folder_views::flow::Rect,
        name_slot: Option<usize>,
        status_slot: Option<usize>,
    ) -> Option<AnyElement> {
        let app = self.app;
        let entry = app.entries.get(index)?;
        let view = self.view;
        let window = self.window;
        let cx = self.cx;
        let mode = self.flow.mode;
        let columns = self.columns;
        let cell_width = rect.right - rect.left;
        let cell_height = rect.bottom - rect.top;
        let wrap = self.flow.caption(index);
        let selected = app.selected.contains(&index);
        let cursor = app.cursor == Some(index);
        let rows_revision = app.rows_revision;
        let path: Arc<Path> = Arc::from(entry.path.as_path());
        let name = SharedString::from(entry.display_name(app.show_file_extensions).into_owned());
        let clicks = view.clone();
        let middle = view.clone();
        let press = view.clone();
        let gesture = crate::click::Row(view.entity_id(), rows_revision, index);
        let row = panel::row(
            ElementId::Path(path.clone()),
            self.flow.place(index),
            cell_width,
            cell_height,
        )
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            let _ = press.update(cx, |app, cx| {
                if app.rows_revision != rows_revision
                    || index >= app.entries.len()
                    || app.editor.is_some()
                {
                    return;
                }
                app.cancel_click_rename();
                let selected = app.selected.contains(&index);
                let focused = app.selected.len() == 1 && app.list_focus.is_focused(window);
                if gesture.press(event, selected, focused, cx) {
                    app.dispatch(
                        Command::Select {
                            index,
                            ctrl: event.modifiers.control,
                            shift: event.modifiers.shift,
                        },
                        window,
                        cx,
                    );
                } else {
                    window.focus(&app.list_focus, cx);
                }
            });
        })
        .on_aux_click(move |event, window, cx| {
            if !event.is_middle_click() {
                return;
            }
            cx.stop_propagation();
            let _ = middle.update(cx, |app, cx| {
                if app.rows_revision == rows_revision {
                    app.dispatch(Command::OpenTabAt(index), window, cx);
                }
            });
        })
        .on_click(move |event, window, cx| {
            cx.stop_propagation();
            let Some(release) = gesture.release(event, cx) else {
                return;
            };
            let _ = clicks.update(cx, |app, cx| {
                if app.rows_revision != rows_revision {
                    return;
                }
                if release.rename && app.selected.len() == 1 && app.selected.contains(&index) {
                    app.rename_after_pause(window, cx);
                } else {
                    app.cancel_click_rename();
                }
                if release.select {
                    app.dispatch(
                        Command::Select {
                            index,
                            ctrl: release.modifiers.control,
                            shift: release.modifiers.shift,
                        },
                        window,
                        cx,
                    );
                }
                if let Some(command) =
                    crate::app::open::Activation::clicked(&release, app.selected.contains(&index))
                {
                    app.dispatch(command, window, cx);
                }
            });
        });
        let scale = window.scale_factor();
        let mut row = row;
        let editing = app.rename_editor(&entry.path).is_some();
        if !editing {
            let entry = entry.clone();
            let caption = name.clone();
            let width = match mode {
                FolderView::Details => columns
                    .name
                    .map(|(slot, w)| w - cells::insets(slot == 0, app.layout.checkboxes)),
                FolderView::List => {
                    Some(cell_width - folder_views::list_insets(app.layout.checkboxes))
                }
                mode if mode.small() => Some(folder_views::small_label(
                    mode,
                    scale,
                    app.layout.checkboxes,
                )),
                FolderView::Tiles => Some(self.flow.tile_label),
                _ if mode.spreads() => Some(mode.label_width(scale)),
                _ => None,
            };
            let archive = entry.archive().is_some();
            row = row.tooltip(move |window, cx| {
                let clipped = width.is_some_and(|w| match wrap {
                    Some(lines) => lines.clipped(&caption, w, window.scale_factor()),
                    None => crate::list_text::measure(&caption, window.scale_factor()) > w,
                });
                crate::app::infotip::show(&entry, clipped.then(|| caption.clone()), archive, cx)
            });
        }
        let active = editing || app.list_focus.is_focused(window);
        let column = if mode == FolderView::Details && cursor && active && !editing {
            app.item_focus.column
        } else {
            0
        };
        let property = if column > 0 {
            cells::focus(
                column,
                selected,
                app.measured_columns(scale)
                    .map(|(field, width)| (width, field == SortColumn::Status)),
                window,
            )
        } else {
            None
        };
        let lifted = cursor && app.list_cues && !editing && property.is_none();
        let (mut row, theme) = item_view::RowState {
            mode,
            compact: app.layout.compact,
            selected,
            cursor: lifted,
            active,
            last: self.flow.ends_group(index),
            held: dragdrop::held_over(&entry.path, entry.is_dir, cx),
        }
        .apply(row, view.clone(), gesture, self.theme, window, cx);
        let icon_size = mode.icon_size(scale).unwrap_or(ROW_ICON_SIZE);
        let cut = app.cut_paths.contains(&entry.path);
        let dimmed = entry.hidden() || cut;
        let image = name_slot.and_then(|slot| self.images.get(slot));
        let badge = self
            .badge
            .as_ref()
            .filter(|_| entry.shortcut() && matches!(image, Some(IconState::Ready(_))));
        let name_icon = crate::item_icon::item_icon(
            image.cloned().and_then(IconState::ready),
            badge.cloned(),
            icon_size,
            scale,
            dimmed,
        );
        let name_icon = if self.menu_row == Some(index) {
            // Keyboard invocation uses the Shell's icon hit rectangle.
            // The drawn icon sits inside that rectangle in Details and Tiles.
            let offset = match mode {
                FolderView::Details => gpui::point(px(1.), px(1.)),
                FolderView::Tiles => gpui::point(px(1.), px(0.)),
                FolderView::Content => gpui::point(px(-2.), px(2.)),
                _ => Default::default(),
            };
            app.context_menu.anchor_icon(index, name_icon, offset)
        } else {
            name_icon
        };
        let caption = Caption {
            status: if mode != FolderView::Details {
                status_slot
                    .and_then(|slot| self.images.get(slot))
                    .cloned()
                    .and_then(IconState::ready)
            } else {
                None
            },
            matches: app.match_spans(&name),
            text: name.clone(),
            editor: app.rename_editor(&entry.path).cloned(),
        };
        row = if mode == FolderView::Details {
            let detail = DetailRow {
                height: cell_height,
                caption,
                icon: name_icon,
                status: status_slot.and_then(|slot| self.images.get(slot)).cloned(),
            };
            self.detail_cells(row, index, column, detail, theme)
        } else {
            item_view::Item {
                caption,
                glyph: name_icon,
                width: cell_width,
                wrap,
                height: cell_height,
                field_kind: folder_views::flow::Labels::tile_kind(&app.rows(), index),
                description: if matches!(mode, FolderView::Tiles | FolderView::Content) {
                    SharedString::from(entry.kind.clone())
                } else {
                    SharedString::default()
                },
                fields: app.content_fields(index),
                checks: app.layout.checkboxes,
                status_slot: self.flow.status,
                meter: None,
            }
            .render(row, mode, theme, window)
        };
        row = row.children(property);
        if app.layout.checkboxes {
            let check_view = view.clone();
            let check = check_box(
                entry.name().to_string(),
                check_box::Choice::Item(selected),
                move |event, window, cx| {
                    let _ = check_view.update(cx, |app, cx| {
                        if app.rows_revision == rows_revision {
                            app.cancel_click_rename();
                            app.dispatch(
                                Command::Select {
                                    index,
                                    ctrl: true,
                                    shift: event.modifiers().shift,
                                },
                                window,
                                cx,
                            );
                        }
                    });
                },
            );
            row = check_box::host(row, panel::check_slot(mode, check));
        }
        if cut {
            // Only the content fades; the selection fill stays as solid as Explorer's.
            row = row.text_color(rgb(theme.muted));
        }
        let focused_field = column > 0 && columns.fields.iter().any(|(slot, ..)| *slot == column);
        let row = item_view::access::focus(row, cursor && !focused_field);
        let row = accessible_row(row, app, index, name, view.clone(), window, mode);
        let row = context_menu::row(row, view.clone(), index, rows_revision);
        let row = if app.rename_editor(&entry.path).is_none() {
            dragdrop::source(row, index, rows_revision, path, view.clone())
        } else {
            row
        };
        let row = if entry.is_dir
            && entry
                .archive()
                .is_none_or(|archive| Format::of(archive).takes_files())
        {
            // A folder a right drag would drop into keeps Explorer's fill, then while its menu asks
            // what to do.
            dragdrop::row_target(row, entry.path.clone(), true, view.clone())
        } else if !entry.is_dir
            && entry.archive().is_none()
            && !entry.is_place()
            && dragdrop::takes_files(&entry.path)
        {
            dragdrop::row_target(row, entry.path.clone(), false, view.clone())
        } else {
            row
        };
        Some(row.into_any_element())
    }
}

/// The row geometry, property worker and icon requests use the same clipped
/// range. Keep absolute grid indices even when most cells are off screen.
#[derive(Default)]
struct VisibleColumns {
    leading: f32,
    name: Option<(usize, f32)>,
    fields: Vec<(usize, SortColumn, f32)>,
    deferred: Vec<SortColumn>,
    status: bool,
}

impl VisibleColumns {
    fn first_visible(&self) -> bool {
        self.fields.first().is_some_and(|(slot, _, _)| *slot == 0)
    }
    fn new(columns: impl Iterator<Item = (SortColumn, f32)>, left: f32, right: f32) -> Self {
        let mut result = Self::default();
        let mut x = 0.;
        for (slot, (field, width)) in columns.enumerate() {
            if x >= right {
                break;
            }
            x += width;
            if x <= left {
                result.leading = x;
                continue;
            }
            if field == SortColumn::Name {
                result.name = Some((slot, width));
            }
            if field.deferred() {
                result.deferred.push(field);
            }
            result.status |= field == SortColumn::Status;
            result.fields.push((slot, field, width));
        }
        result
    }
}

impl RowRenderer<'_> {
    fn detail_cells(
        &self,
        row: Stateful<Div>,
        index: usize,
        focused: usize,
        mut detail: DetailRow,
        theme: Theme,
    ) -> Stateful<Div> {
        let columns = self.columns;
        let scale = self.window.scale_factor();
        let app = self.app;
        let mut row = row;
        if columns.leading > 0. {
            row = row.child(div().flex_none().w(px(columns.leading)));
        }
        let mut name = Some(detail.caption);
        let mut icon = Some(detail.icon);
        for &(slot, field, width) in &columns.fields {
            let leading = if slot == 0 {
                icon.take().map(|icon| cells::icon(icon, scale))
            } else {
                None
            };
            let said = Said::new(app.field_label(field), field.canonical(), self.window)
                .map(|said| said.at(index, slot, self.app.layout.compact));
            let cell = if field == SortColumn::Name {
                cells::filename(
                    slot,
                    said,
                    width,
                    app.layout.checkboxes,
                    name.take().expect("one filename column"),
                    leading,
                    theme,
                )
            } else {
                let text = app.cell_label(index, field);
                if field == SortColumn::Folder {
                    row = row.aria_description(text.clone());
                }
                let status = if field == SortColumn::Status {
                    Some(match detail.status.take() {
                        Some(IconState::Ready(image)) => cells::status_icon(
                            img(image)
                                .size(px(STATUS_ICON_SIZE))
                                .flex_none()
                                .into_any_element(),
                            scale,
                        ),
                        _ => div().size(px(STATUS_ICON_SIZE)).into_any_element(),
                    })
                } else {
                    None
                };
                if let Some(icon) = leading {
                    cells::leading_field(
                        said,
                        width,
                        app.layout.checkboxes,
                        icon,
                        text,
                        app.right_aligned(field),
                        status,
                        theme,
                    )
                } else if let Some(status) = status {
                    cells::field(slot, said, width, &text, false).child(status)
                } else {
                    let matches = if field.is_text() {
                        app.match_spans(&text)
                    } else {
                        Vec::new()
                    };
                    let end = app.right_aligned(field);
                    cells::marked(slot, said, width, text, end, &matches, theme)
                }
            };
            let cell = if field == SortColumn::Status {
                cell
            } else {
                cells::align_text(cell, detail.height, scale)
            };
            if slot == 0 {
                row = row.child(cell);
                continue;
            }
            row = row.child(item_view::access::focus(cell, slot == focused));
        }
        row
    }
}

pub(crate) fn local_time(value: SystemTime) -> Option<SYSTEMTIME> {
    // FILETIME counts 100 ns ticks from 1601-01-01. Check the range before
    // handing the result to Windows, including values before the Unix epoch.
    const UNIX_EPOCH_TICKS: i128 = 116_444_736_000_000_000;
    let unix_ticks = match value.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(duration) => i128::try_from(duration.as_nanos() / 100).ok()?,
        Err(error) => -i128::try_from(error.duration().as_nanos().div_ceil(100)).ok()?,
    };
    let ticks = u64::try_from(UNIX_EPOCH_TICKS + unix_ticks).ok()?;
    let file_time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        FileTimeToSystemTime(&file_time, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTimeEx(None, &utc, &mut local).ok()?;
    }
    Some(local)
}

pub(crate) fn format_date(value: SystemTime) -> Option<String> {
    let region = crate::locale::region();
    date_in(
        value,
        region.map_or(PCWSTR::null(), |name| PCWSTR(name.as_ptr())),
    )
}

/// The date and time as `region` writes them, or the user's own if it is null.
fn date_in(value: SystemTime, region: PCWSTR) -> Option<String> {
    let local = local_time(value)?;
    let mut date = [0u16; 96];
    let mut time = [0u16; 96];
    let default = PCWSTR::null();
    // The pointers refer to initialized stack values and correctly sized buffers.
    let (date_len, time_len) = unsafe {
        (
            GetDateFormatEx(
                region,
                DATE_SHORTDATE,
                Some(&local),
                default,
                Some(&mut date),
                default,
            ),
            GetTimeFormatEx(
                region,
                TIME_NOSECONDS,
                Some(&local),
                default,
                Some(&mut time),
            ),
        )
    };
    if date_len > 0 && time_len > 0 {
        let date = String::from_utf16_lossy(&date[..date_len as usize - 1]);
        let time = String::from_utf16_lossy(&time[..time_len as usize - 1]);
        Some(format!("{date} {time}"))
    } else {
        Some(format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute
        ))
    }
}

/// The size in whole kilobytes, as the list of search results has it, and as folders do that are
/// not directories.
pub(crate) fn format_kilobytes(bytes: u64) -> String {
    use windows::Win32::UI::Shell::StrFormatKBSizeW;
    let mut buffer = [0u16; 32];
    if unsafe { StrFormatKBSizeW(bytes as i64, &mut buffer) }.is_null() {
        return format_size(bytes);
    }
    let length = buffer.iter().position(|&unit| unit == 0).unwrap_or(0);
    String::from_utf16_lossy(&buffer[..length])
}
pub(crate) fn format_size(bytes: u64) -> String {
    use windows::Win32::UI::Shell::StrFormatByteSizeW;

    // Explorer formats sizes with the Shell's own formatter, which spells out "bytes" below
    // one kilobyte, uses KB rather than KiB, and keeps three significant digits.
    let mut buffer = [0u16; 32];
    let written = unsafe { StrFormatByteSizeW(bytes as i64, &mut buffer) };
    if !written.is_null() {
        let text: Vec<u16> = buffer
            .iter()
            .copied()
            .take_while(|&unit| unit != 0)
            .collect();
        if !text.is_empty() {
            return String::from_utf16_lossy(&text);
        }
    }
    trf(Text::Bytes, &[&bytes])
}

#[cfg(test)]
mod column_tests {
    use super::*;
    #[test]
    fn a_region_writes_dates_its_own_way() {
        let noon = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_796_817_600);
        let date = |region| date_in(noon, region).unwrap();
        assert!(date(windows::core::w!("zh-CN")).starts_with("2026/12/"));
        assert!(date(windows::core::w!("ko-KR")).starts_with("2026-12-"));
        assert!(date(windows::core::w!("en-US")).starts_with("12/"));
    }
    #[test]
    fn reordered_headers_do_not_move_icons_to_the_name_column() {
        use SortColumn::*;
        let order = [(Modified, 139.), (Name, 272.), (Kind, 120.)];
        let left = VisibleColumns::new(order.into_iter(), 0., 139.);
        assert!(left.first_visible());
        assert_eq!(left.name, None);
        let name = VisibleColumns::new(order.into_iter(), 139., 406.);
        assert!(!name.first_visible());
        assert_eq!(name.name, Some((1, 272.)));
        assert_eq!(name.leading, 139.);
    }
    #[test]
    fn clipping_keeps_partial_columns_and_skips_hidden_property_work() {
        use SortColumn::*;
        let columns = [
            (Name, 300.),
            (Status, 75.),
            (Authors, 180.),
            (Kind, 140.),
            (Tags, 130.),
        ];
        let first = VisibleColumns::new(columns.into_iter(), 0., 375.);
        assert!(first.status && first.deferred.is_empty());
        assert_eq!(first.name, Some((0, 300.)));
        assert!(first.first_visible());
        let middle = VisibleColumns::new(columns.into_iter(), 376., 695.);
        assert!(middle.name.is_none() && !middle.status);
        assert_eq!(middle.leading, 375.);
        assert_eq!(middle.deferred, [Authors]);
        assert_eq!(middle.fields[1], (3, Kind, 140.));
        assert_eq!(
            VisibleColumns::new(columns.into_iter(), 554., 696.).deferred,
            [Authors, Tags]
        );
    }
}
