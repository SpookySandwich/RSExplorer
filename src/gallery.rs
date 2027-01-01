//! Explorer's Gallery indexes the Shell collection once and virtualizes by row. A tab
//! keeps file metadata and indices, never a bitmap per photo. The first batch is usable
//! while the worker finishes, and the Shell icon cache only sees the current viewport.

use crate::locale::{Text, tr, trf};
mod catalog;
mod library;
mod photos;
mod rows;
use catalog::Catalog;
use photos::Order;
use rows::{Rows, UNKNOWN_ASPECT};

pub(crate) fn collection_roots() -> Vec<std::path::PathBuf> {
    let Ok(_apartment) = crate::shell::Apartment::ole() else {
        return Vec::new();
    };
    library::sources().unwrap_or_default()
}

use std::{
    collections::HashMap,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use gpui::{
    AnyElement, App, AppContext, Bounds, Context, DispatchPhase, Div, Entity, FocusHandle,
    InteractiveElement, IntoElement, ListSizingBehavior, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement, Pixels, Render, Role, ScrollStrategy,
    SharedString, StatefulInteractiveElement, Styled, StyledImage, Subscription,
    UniformListScrollHandle, WeakEntity, Window, canvas, div, fill, img, point,
    prelude::FluentBuilder, px, relative, rgb, size, uniform_list,
};

use crate::{
    app::{Command, RSExplorer},
    details::{format_date, format_size},
    fluent::Theme,
    folder_views::FolderView,
    icons::{Icon, icon},
    page::{
        grid,
        items::{self, Collection, Items, Target},
        shell::{receive, shell_worker},
    },
    scrollbar,
    shell_icons::{IconKey, IconState, ShellIcons},
    view,
};

const GAP: f32 = 12.;
const RAIL: f32 = 88.;
/// The room over the pictures, where the month is.
const HEADING: f32 = 61.;
const INSET: f32 = 30.;

#[derive(Clone)]
struct Picture {
    place: PathBuf,
    /// Windows' own date for it, which it is ordered by.
    dated: Option<SystemTime>,
    modified: Option<SystemTime>,
    kind: Arc<str>,
    media: photos::Media,
    size: Option<u64>,
}

impl Picture {
    fn label(&self) -> &str {
        self.place
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
    }

    fn date(&self) -> Option<String> {
        self.date_time().and_then(format_date)
    }

    fn tooltip(&self) -> String {
        let stem = self.place.file_stem().unwrap_or_default().to_string_lossy();
        let directory = self
            .place
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .display();
        let kind = &self.kind;
        let mut text = trf(
            Text::LabelValue,
            &[&tr(Text::Path), &format_args!("{stem} ({directory})")],
        );
        let mut line = |label, value: &dyn std::fmt::Display| {
            text.push('\n');
            text.push_str(&trf(Text::LabelValue, &[&tr(label), value]));
        };
        line(Text::ItemType, kind);
        if let Some(date) = self.date() {
            line(Text::Date, &date);
        }
        if let Some(bytes) = self.size {
            line(Text::Size, &format_size(bytes));
        }
        text
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Layout {
    columns: usize,
    inset: f32,
    width: f32,
    rail: f32,
    pitch: f32,
    height: f32,
}

impl Layout {
    fn measure(width: f32, mode: FolderView, timeline: bool) -> Self {
        debug_assert!(mode.is_grid());
        let inset = if width >= 440. { INSET } else { 12. };
        let rail = if timeline && width >= 510. { RAIL } else { 18. };
        let width = (width - inset - rail).max(1.);
        let height = match mode {
            FolderView::ExtraLarge => 320.,
            FolderView::Large => 256.,
            FolderView::Medium => 160.,
            FolderView::Zoomed(n) => match n {
                16..=48 => 96. + (n - 16) as f32 * 2.,
                49..=96 => 160. + (n - 48) as f32 * 2.,
                _ => 256. + n.saturating_sub(96) as f32 * 0.4,
            },
            _ => 96.,
        };
        let columns = ((width + GAP) / (height * 1.26 + GAP)).round().max(1.) as usize;
        let height = height.min(width.max(56.));
        Self {
            columns,
            inset,
            width,
            rail,
            height,
            pitch: height + GAP,
        }
    }
}

#[derive(Clone, Copy)]
struct Scrub {
    start: Pixels,
    dragging: bool,
}

pub(crate) struct GalleryPage {
    items: Items,
    catalog: Entity<Catalog>,
    _catalog_changes: Subscription,
    records: Arc<[Picture]>,
    order: Arc<Order>,
    rows: Rows,
    sources: Arc<[PathBuf]>,
    root: Option<PathBuf>,
    layout: Layout,
    scroll: UniformListScrollHandle,
    scrub: Option<Scrub>,
    generation: u64,
    indexing: bool,
}

impl GalleryPage {
    pub(crate) fn new(rsexplorer: WeakEntity<RSExplorer>, cx: &mut Context<Self>) -> Self {
        let catalog = Catalog::shared(cx);
        let changes = cx.observe(&catalog, |page, _, cx| page.catalog_changed(cx));
        let snapshot = catalog.read(cx).snapshot.clone();
        Self {
            catalog,
            _catalog_changes: changes,
            // Explorer has it in this order and no other, and nothing to change it with.
            items: Items::new(rsexplorer, cx, FolderView::Medium, None),
            records: snapshot.pictures,
            order: snapshot.by_date,
            rows: Rows::default(),
            sources: snapshot.roots,
            root: None,
            layout: Layout::measure(0., FolderView::Medium, false),
            scroll: UniformListScrollHandle::new(),
            scrub: None,
            generation: 0,
            indexing: false,
        }
    }

    pub(crate) fn counts(&self) -> (usize, usize) {
        (self.len(), self.items.selection.selected.len())
    }
    /// The first pictures are drawn before it is known how many there are.
    pub(crate) fn counting(&self, cx: &App) -> bool {
        self.catalog.read(cx).partial()
    }
    pub(crate) fn focus_handle(&self) -> FocusHandle {
        self.items.focus.clone()
    }
    fn picture(&self, index: usize) -> Option<&Picture> {
        self.records.get(*self.order.ids.get(index)?)
    }

    fn aspect(&self, index: usize) -> f32 {
        self.picture(index)
            .and_then(|picture| picture.media.aspect())
            .unwrap_or(UNKNOWN_ASPECT)
    }

    fn reflow(&mut self) {
        self.rows = Rows::new(self.len(), self.layout, |index| self.aspect(index));
    }

    pub(crate) fn refresh_now(&mut self, cx: &mut Context<Self>) {
        self.catalog.update(cx, Catalog::refresh);
    }

    fn catalog_changed(&mut self, cx: &mut Context<Self>) {
        let catalog = self.catalog.read(cx);
        self.sources = catalog.snapshot.roots.clone();
        if (!catalog.loading || !self.sources.is_empty())
            && self
                .root
                .as_ref()
                .is_some_and(|root| !self.sources.contains(root))
        {
            self.root = None;
        }
        if !Arc::ptr_eq(&catalog.snapshot.pictures, &self.records) {
            self.reindex(cx);
        }
        cx.notify();
    }

    /// A folder chosen, a preview and the final result may race. Paint only the newest request.
    fn reindex(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let snapshot = self.catalog.read(cx).snapshot.clone();
        let root = self.root.clone();
        if root.is_none() {
            self.install(snapshot.pictures, snapshot.by_date, cx);
            return;
        }
        self.indexing = true;
        let task = cx.background_spawn(async move {
            let order = Order::make(&snapshot.pictures, root.as_deref());
            (snapshot.pictures, Arc::new(order))
        });
        cx.spawn(async move |this, cx| {
            let (records, order) = task.await;
            let _ = this.update(cx, |page, cx| {
                if generation == page.generation {
                    page.install(records, order, cx);
                }
            });
        })
        .detach();
    }

    fn install(&mut self, records: Arc<[Picture]>, order: Arc<Order>, cx: &mut Context<Self>) {
        let selection = &mut self.items.selection;
        if !selection.selected.is_empty() || selection.cursor.is_some() {
            if Arc::ptr_eq(&records, &self.records) {
                // Reordering a shared catalog only needs its integer row IDs.
                let mut positions = vec![usize::MAX; records.len()];
                for (index, &id) in order.ids.iter().enumerate() {
                    positions[id] = index;
                }
                selection.remap(|i| {
                    let index = positions[*self.order.ids.get(i)?];
                    (index != usize::MAX).then_some(index)
                });
            } else if selection.selected.len() <= 2 {
                selection.remap(|i| {
                    let path = &self.records[*self.order.ids.get(i)?].place;
                    order.ids.iter().position(|&id| records[id].place == *path)
                });
            } else {
                let positions: HashMap<_, _> = order
                    .ids
                    .iter()
                    .enumerate()
                    .map(|(i, &id)| (&records[id].place, i))
                    .collect();
                selection.remap(|i| {
                    positions
                        .get(&self.records[*self.order.ids.get(i)?].place)
                        .copied()
                });
            }
        }
        self.records = records;
        self.order = order;
        self.indexing = false;
        self.reflow();
        self.items.rows_changed();
        if let Some(index) = self.items.selection.cursor {
            self.reveal(index);
        }
        cx.notify();
    }

    fn top_row(&self) -> usize {
        let offset = self.scroll.0.borrow().base_handle.offset();
        (-f32::from(offset.y) / self.layout.pitch).floor().max(0.) as usize
    }

    fn manage(&mut self, window: &Window, cx: &mut Context<Self>) {
        let owner = crate::owner_hwnd(window);
        let result = shell_worker(move || library::manage(owner));
        cx.spawn(async move |this, cx| {
            let result = receive(result).await;
            let _ = this.update(cx, |page, cx| {
                match result {
                    Ok(()) => page.refresh_now(cx),
                    Err(error) => page.items.report(error, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl GalleryPage {
    /// The folders its pictures come from, and which of them alone is shown.
    pub(crate) fn sources(&self) -> (&[PathBuf], Option<usize>) {
        let shown = self
            .root
            .as_ref()
            .and_then(|root| self.sources.iter().position(|p| p == root));
        (&self.sources, shown)
    }
    /// Shows every folder, one of them, or where they are chosen, as its menu lists them.
    pub(crate) fn show_source(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.items.focus.clone().focus(window, cx);
        if row > self.sources.len() {
            self.manage(window, cx);
        } else {
            self.root = row
                .checked_sub(1)
                .and_then(|i| self.sources.get(i))
                .cloned();
            self.items.selection = items::Selection::default();
            self.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
            self.reindex(cx);
        }
        cx.notify();
    }
}

impl Collection for GalleryPage {
    fn scroll_handle(&self) -> gpui::ScrollHandle {
        self.scroll.0.borrow().base_handle.clone()
    }
    fn loading(&self, cx: &gpui::App) -> bool {
        self.catalog.read(cx).loading || self.indexing
    }
    fn settings(&self) -> crate::page::history::Settings {
        crate::page::history::Settings::Gallery {
            root: self.root.clone(),
        }
    }
    fn restore_settings(
        &mut self,
        settings: crate::page::history::Settings,
        cx: &mut Context<Self>,
    ) {
        if let crate::page::history::Settings::Gallery { root } = settings {
            self.root = root;
            if self.root.is_some() {
                self.reindex(cx);
            }
        }
    }
    fn items(&self) -> &Items {
        &self.items
    }
    fn items_mut(&mut self) -> &mut Items {
        &mut self.items
    }
    fn len(&self) -> usize {
        self.order.ids.len()
    }
    fn target(&self, index: usize) -> Option<Target<'_>> {
        Some(Target::File(&self.picture(index)?.place))
    }
    fn label(&self, index: usize) -> &str {
        self.picture(index)
            .map_or("", |p| p.caption(self.items.extensions))
    }
    fn bytes(&self, index: usize) -> Option<u64> {
        self.picture(index)?.size
    }
    fn entry(&self, index: usize) -> Option<crate::listing::Entry> {
        let picture = self.picture(index)?;
        Some(crate::listing::Entry::new(crate::listing::Record {
            details: crate::listing::Details::Label(picture.label().into()),
            path: picture.place.clone(),
            kind: picture.kind.clone(),
            suffix: crate::listing::types::of(&picture.place, false).suffix,
            is_dir: false,
            size: picture.size,
            modified: picture.modified,
            sync: None,
        }))
    }
    fn columns(&self) -> usize {
        self.layout.columns
    }
    fn overlay_check(&self) -> bool {
        true
    }
    fn drag_access(&self) -> crate::shell::drag::Access {
        crate::shell::drag::Access::Transfer
    }
    fn modern_menu(&self) -> bool {
        !self.items.selection.selected.is_empty()
    }
    fn hover_fill(&self) -> bool {
        false
    }
    fn page_rows(&self) -> usize {
        (f32::from(self.scroll.0.borrow().base_handle.bounds().size.height) / self.layout.pitch)
            .floor()
            .max(1.) as usize
    }
    fn reveal(&self, index: usize) {
        self.scroll
            .scroll_to_item(self.rows.row(index), ScrollStrategy::Nearest);
    }
    fn travel(&self, key: &str, cursor: Option<usize>) -> Option<usize> {
        self.rows
            .travel(key, cursor, self.page_rows(), |i| self.aspect(i))
    }
    fn supports(&self, command: &Command) -> bool {
        if matches!(
            command,
            Command::Recycle | Command::Cut | Command::DeletePermanently
        ) {
            return !self.items.selection.selected.is_empty();
        }
        matches!(command, Command::SetFolderView(view) if view.is_grid())
    }
    fn apply(&mut self, command: &Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Command::SetFolderView(mode) = *command {
            if !mode.is_grid() {
                return false;
            }
            self.items.mode = mode;
            self.items.reset_input();
            self.items.focus.focus(window, cx);
            cx.notify();
        } else {
            return false;
        }
        true
    }
}

fn aspect(image: &IconState) -> f32 {
    let IconState::Ready(image) = image else {
        return UNKNOWN_ASPECT;
    };
    let size = image.size(0);
    u32::from(size.width) as f32 / u32::from(size.height).max(1) as f32
}

impl GalleryPage {
    fn rows(
        entity: &Entity<Self>,
        range: Range<usize>,
        layout: Layout,
        theme: Theme,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<Div> {
        let page = entity.read(cx);
        let first = page.rows.first(range.start);
        let points = layout.height * 1.65;
        let keys = (first..page.rows.first(range.end))
            .filter_map(|i| {
                let picture = page.picture(i)?;
                Some(IconKey::picture(
                    picture.place.as_os_str(),
                    points,
                    window.scale_factor(),
                    picture.modified,
                ))
            })
            .collect::<Vec<_>>();
        let images = ShellIcons::items(&keys, window, cx);
        let scale = window.scale_factor();
        let page = entity.read(cx);
        let focused = page.items.focus.is_focused(window) && window.is_window_active();
        range
            .map(|row| {
                let indices = page.rows.range(row);
                let images = &images[indices.start - first..indices.end - first];
                let widths = rows::widths(
                    layout,
                    indices.clone().zip(images).map(|(i, image)| {
                        page.picture(i)
                            .and_then(|photo| photo.media.aspect())
                            .unwrap_or_else(|| aspect(image))
                    }),
                    row + 1 == page.rows.len(),
                );
                let widths = rows::laid_out(&widths, scale);
                let cells = images.iter().enumerate().filter_map(|(column, image)| {
                    let index = indices.start + column;
                    let photo = page.picture(index)?;
                    let selected = page.items.selection.selected.contains(&index);
                    let label = page.label(index);
                    let cut = page.items.is_cut(&photo.place, cx);

                    let cursor = focused && page.items.selection.cursor.or(Some(0)) == Some(index);
                    let cell = {
                        let picture = match image {
                            IconState::Ready(image) => img(image.clone())
                                .size_full()
                                .object_fit(ObjectFit::Cover)
                                .rounded(px(4.))
                                .into_any_element(),
                            IconState::Pending | IconState::Type(_) | IconState::Absent => {
                                div().into_any_element()
                            }
                        };
                        div()
                            .id(("gallery-picture", index))
                            .aria_label(SharedString::from(label.to_owned()))
                            .relative()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .ml(px(widths[column].0))
                            .w(px(widths[column].1))
                            .h(px(layout.height))
                            .overflow_hidden()
                            .rounded(px(4.))
                            .bg(rgb(theme.window))
                            .child(
                                div()
                                    .size_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(cut, |image| image.opacity(0.45))
                                    .child(picture),
                            )
                            .children(photo.media.length().map(|length| {
                                div()
                                    .absolute()
                                    .left(px(5.))
                                    .top(px(5.))
                                    .h(px(35.))
                                    .px(px(8.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(4.))
                                    .bg(rgb(theme.menu_fill))
                                    .text_size(px(14.))
                                    .child(length)
                            }))
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .rounded(px(4.))
                                    .border_2()
                                    .border_color(if selected {
                                        rgb(theme.field_accent())
                                    } else if cursor {
                                        rgb(theme.text)
                                    } else {
                                        gpui::rgba(0)
                                    })
                                    .hover(move |style| style.border_color(rgb(theme.text))),
                            )
                            .when(selected && !page.items.checkboxes, |cell| {
                                cell.child(
                                    div()
                                        .absolute()
                                        .top(px(6.))
                                        .left(px(6.))
                                        .size(px(18.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(4.))
                                        .bg(rgb(theme.field_accent()))
                                        .child(icon(Icon::Check, 14., rgb(theme.on_accent))),
                                )
                            })
                    };
                    let weak = entity.downgrade();
                    let tooltip = weak.clone();
                    let cell = cell.tooltip(move |_, cx| {
                        let text = tooltip
                            .read_with(cx, |page, _| page.picture(index).map(Picture::tooltip))
                            .ok()
                            .flatten()
                            .unwrap_or_default();
                        view::tooltip(&text, "", cx)
                    });
                    Some(items::item(cell, weak, index, page, theme, window, cx))
                });
                div()
                    .flex()
                    .flex_none()
                    .items_start()
                    .w_full()
                    .h(px(layout.pitch))
                    .children(cells)
            })
            .collect()
    }

    fn scrub_to(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let bounds = self.scroll.0.borrow().base_handle.bounds();
        let fraction =
            (f32::from(y - bounds.top()) - 20.) / (f32::from(bounds.size.height) - 54.).max(1.);
        let rows = self.rows.len();
        let index = (fraction.clamp(0., 1.) * rows.saturating_sub(1) as f32).round() as usize;
        self.scroll
            .scroll_to_item_strict(index, ScrollStrategy::Top);
        cx.notify();
    }

    fn timeline(&self, theme: Theme, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        if self.layout.rail != RAIL {
            return None;
        }
        let handle = self.scroll.0.borrow().base_handle.clone();
        let rows = self.rows.len();
        let content = rows as f32 * self.layout.pitch;
        let height = (f32::from(window.viewport_size().height) - 270.).max(18.);
        let marks = self
            .order
            .years
            .iter()
            .map(|&(year, index)| (year, self.rows.row(index)))
            .collect::<Vec<_>>();
        let years = year_positions(&marks, rows, height);
        let arrow = |down: bool| {
            let (name, label, icon) = if down {
                ("gallery-down", tr(Text::Next), "\u{F08E}")
            } else {
                ("gallery-up", tr(Text::Previous), "\u{F090}")
            };
            div()
                .id(name)
                .role(Role::Button)
                .aria_label(label)
                .flex()
                .items_center()
                .justify_center()
                .w(px(44.))
                .h(px(20.))
                .flex_none()
                .rounded(px(4.))
                .font_family(crate::shell::artwork::symbol_font())
                .text_size(px(10.))
                .child(icon)
                .hover(move |style| style.bg(rgb(theme.hover)))
                .on_click(cx.listener(move |page, _, window, cx| {
                    cx.stop_propagation();
                    let row = page
                        .top_row()
                        .saturating_add_signed(if down { 1 } else { -1 })
                        .min(rows.saturating_sub(1));
                    page.scroll.scroll_to_item_strict(row, ScrollStrategy::Top);
                    page.items.focus.focus(window, cx);
                    cx.notify();
                }))
        };
        let owner = cx.weak_entity();
        let marks = div()
            .id("gallery-years")
            .flex_1()
            .relative()
            .w(px(50.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|page, event: &MouseDownEvent, window, cx| {
                    page.scrub = Some(Scrub {
                        start: event.position.y,
                        dragging: false,
                    });
                    page.items.focus.focus(window, cx);
                }),
            )
            .on_click(cx.listener(|page, event: &gpui::ClickEvent, _, cx| {
                cx.stop_propagation();
                page.scrub_to(event.position().y, cx);
            }))
            .children(years.into_iter().map(|(year, index, fraction)| {
                let label = SharedString::from(year.to_string());
                div()
                    .id(("gallery-year", usize::from(year)))
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .absolute()
                    .w_full()
                    .text_center()
                    .h(px(12.))
                    .line_height(px(12.))
                    .top(relative(fraction))
                    .mt(px(-1.))
                    .text_size(px(14.))
                    .child(label)
                    .hover(move |style| style.text_color(rgb(theme.field_accent())))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        cx.stop_propagation();
                        page.scroll
                            .scroll_to_item_strict(index, ScrollStrategy::Top);
                        cx.notify();
                    }))
            }))
            .child(
                canvas(
                    move |bounds, _, _| {
                        let reach = (content - f32::from(handle.bounds().size.height)).max(1.);
                        let position = (-f32::from(handle.offset().y) / reach).clamp(0., 1.);
                        Bounds::new(
                            point(
                                bounds.left() + px(10.),
                                bounds.top() + (bounds.size.height - px(2.)) * position,
                            ),
                            size(px(30.), px(2.)),
                        )
                    },
                    move |_, bounds, window, _| {
                        window.paint_quad(
                            fill(bounds, rgb(theme.field_accent())).corner_radii(px(1.)),
                        );
                        // Keep tracking the pointer outside the narrow year labels. A real
                        // drag consumes its release, so the year under it cannot jump again.
                        let moving = owner.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                            if phase != DispatchPhase::Capture {
                                return;
                            }
                            let Ok(Some(press)) = moving.read_with(cx, |page, _| page.scrub) else {
                                return;
                            };
                            let _ = moving.update(cx, |page, cx| {
                                if event.pressed_button != Some(MouseButton::Left) {
                                    page.scrub = None;
                                } else if press.dragging
                                    || (event.position.y - press.start).abs() > px(2.)
                                {
                                    cx.stop_propagation();
                                    page.scrub = Some(Scrub {
                                        dragging: true,
                                        ..press
                                    });
                                    page.scrub_to(event.position.y, cx);
                                }
                            });
                        });
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                            if phase != DispatchPhase::Capture || event.button != MouseButton::Left
                            {
                                return;
                            }
                            let _ = owner.update(cx, |page, cx| {
                                if page.scrub.take().is_some_and(|press| press.dragging) {
                                    cx.stop_propagation();
                                    page.scrub_to(event.position.y, cx);
                                }
                            });
                        });
                    },
                )
                .absolute()
                .inset_0(),
            );
        Some(
            div()
                .flex()
                .flex_col()
                .items_center()
                .flex_none()
                .w(px(RAIL))
                .pl(px(16.))
                .pb(px(14.))
                .child(arrow(false))
                .child(marks)
                .child(arrow(true))
                .into_any_element(),
        )
    }
}

/// Position years at the start of their actual rows. Very small groups still
/// participate in scrubbing, but their labels must not displace larger years.
fn year_positions(years: &[(u16, usize)], count: usize, height: f32) -> Vec<(u16, usize, f32)> {
    let mut marks = Vec::new();
    let line = 12. / height.max(1.);
    let fraction = |index: usize| index as f32 / count.max(1) as f32;
    let mut next = 0.;
    for (i, &(year, row)) in years.iter().enumerate() {
        let end = years.get(i + 1).map_or(count, |&(_, row)| row);
        if !marks.is_empty() && fraction(end.saturating_sub(row)) < 0.5 * line {
            continue;
        }
        let y = fraction(row).max(next);
        if !marks.is_empty() && y + line > 1. {
            break;
        }
        marks.push((year, row, y));
        next = y + line;
    }
    marks
}

impl GalleryPage {
    fn anchor(&self) -> rows::Anchor {
        rows::Anchor::capture(
            &self.scroll,
            self.layout.pitch,
            self.items.selection.cursor,
            |row| self.rows.first(row),
            |index| self.rows.row(index),
        )
    }
}

impl Render for GalleryPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let status = if self.len() == 0 {
            Some(if self.catalog.read(cx).loading || self.indexing {
                tr(Text::WorkingOnIt)
            } else {
                tr(Text::FolderIsEmpty)
            })
        } else {
            None
        };
        let status = status.map(|text| grid::status_in(text, theme.text, theme));
        let page = div()
            .id("gallery")
            .role(Role::Pane)
            .aria_label(tr(Text::Gallery))
            .track_focus(&self.items.focus)
            .on_key_down(cx.listener(items::keyboard))
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .relative()
            .bg(rgb(theme.surface))
            .text_color(rgb(theme.text))
            .font_family("Segoe UI")
            .text_size(px(12.));
        let layout = Layout::measure(
            self.items.layout(window, cx),
            self.items.mode,
            !self.order.years.is_empty(),
        );
        let reflow = layout != self.layout || self.rows.len() == 0 && self.len() > 0;
        if reflow || self.items.shrinking {
            let anchor = self.anchor();
            if reflow {
                self.layout = layout;
                self.reflow();
            }
            let row = self.rows.row(anchor.index);
            anchor.restore(&self.scroll, layout.pitch, row, self.items.shrinking);
        }
        crate::page::history::finish(self, cx);
        let entity = cx.entity();
        let rows = self.rows.len();
        let list = uniform_list("gallery-pictures", rows, move |range, window, cx| {
            Self::rows(&entity, range, layout, theme, window, cx)
        })
        .with_sizing_behavior(ListSizingBehavior::Auto)
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0()
        .min_w_0();

        // It stays over the pictures as they go by, and is the month of the first in view.
        let month = self
            .picture(self.rows.first(self.top_row()))
            .and_then(Picture::month);
        let timeline = self.timeline(theme, window, cx);
        let rail = timeline
            .is_none()
            .then(|| {
                scrollbar::thumb_of(
                    &self.scroll.0.borrow().base_handle,
                    rows as f64 * f64::from(layout.pitch),
                )
            })
            .flatten();
        page.on_mouse_down(MouseButton::Right, cx.listener(items::background_press))
            .on_click(cx.listener(items::clear))
            .children(status)
            .children(month.map(|month| {
                div()
                    .id("gallery-month")
                    .role(Role::Heading)
                    .aria_label(month.clone())
                    .absolute()
                    .left(px(layout.inset - 1.))
                    .top(px(18.))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .text_size(px(14.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(month)
            }))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .min_h_0()
                    .min_w_0()
                    .relative()
                    .pl(px(layout.inset))
                    .mt(px(HEADING))
                    .when(timeline.is_none(), |body| body.pr(px(layout.rail)))
                    .child(
                        crate::item_view::access::list(
                            div().id("gallery-list"),
                            tr(Text::Pictures),
                            self.len(),
                        )
                        .relative()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .child(list)
                        .child(self.items.surface.layer(
                            &self.scroll.0.borrow().base_handle,
                            Some(rows as f32 * layout.pitch),
                            cx,
                        )),
                    )
                    .children(timeline)
                    .children(rail),
            )
    }
}
