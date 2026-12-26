//! Explorer's rubber-band selection.
//!
//! A press on the item view's empty space that travels draws a translucent band from where it
//! began to the pointer, and every item the band touches is selected while it moves. Ctrl turns
//! each touched item over against the selection the press began with, as the Windows list view
//! does. Past the list's top or bottom edge the list scrolls under the band, which stays pinned
//! to the items it began on.
//!
//! Dragging a tile picks it up anywhere inside its bounds. Other views
//! reserve the icon and rendered text for dragging items. A click in
//! unused cell space still selects the row until a band begins.

use std::{collections::BTreeSet, time::Duration};

use gpui::{
    AnyElement, App, BorderStyle, Bounds, ContentMask, Context, DispatchPhase, EntityId, Global,
    Hitbox, HitboxBehavior, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PaintQuad, Pixels, Point, ScrollHandle, Styled, WeakEntity, Window, canvas, point, px, quad,
    rgb, rgba, size,
};

use crate::{
    app::RSExplorer,
    fluent::Theme,
    folder_views::{self, FolderView, flow::Flow},
    item_view::columns::INK_END,
};

/// How far a press travels before it is a band rather than a click: the threshold GPUI starts
/// an item drag at, so the two gestures part at the same distance.
const THRESHOLD: f64 = 2.;
/// Explorer edges its band in the system highlight blue...
/// The same in a contrast theme is the theme's own highlight.
const EDGE: u32 = 0x0078D7;
/// ...and fills it with a deeper blue at about a third, as measured over the dark pane.
const FILL: u32 = 0x0065C857;
/// The fastest the list scrolls under a band held past its edge, in points a tick.
const MAX_SCROLL_STEP: f32 = 48.;
const SCROLL_TICK: Duration = Duration::from_millis(16);

/// An item pane with stable indices within each revision. The rubber band
/// uses the same geometry as painting, even in a column-major list.
pub(crate) trait Source: 'static {
    fn revision(&self) -> u64;
    fn focus(&self) -> &gpui::FocusHandle;
    fn selection(&self) -> &crate::app::Selected;
    fn band(&mut self, selection: BTreeSet<usize>, anchor: Option<usize>, press: Option<usize>);
    fn grabs(&self, flow: &Flow, index: usize, local: (f32, f32), window: &Window) -> bool;
}

impl Source for RSExplorer {
    fn revision(&self) -> u64 {
        self.rows_revision
    }
    fn focus(&self) -> &gpui::FocusHandle {
        &self.list_focus
    }
    fn selection(&self) -> &crate::app::Selected {
        &self.selected
    }
    fn band(&mut self, selection: BTreeSet<usize>, anchor: Option<usize>, press: Option<usize>) {
        self.select_marquee(selection, anchor, press);
    }
    fn grabs(&self, flow: &Flow, index: usize, local: (f32, f32), window: &Window) -> bool {
        let Some(entry) = self.entries.get(index) else {
            return false;
        };
        if self.rename_editor(&entry.path).is_some() {
            return true;
        }
        if flow.mode == FolderView::Details {
            let scale = window.scale_factor();
            return crate::item_view::columns::grabs_line(local.1, self.layout.compact, scale)
                && crate::details::grabs_detail(self, index, local.0, scale);
        }
        let label = entry.display_name(self.show_file_extensions);
        flow.grabs_label(index, &label, self.content_fields(index), local, window)
    }
}

impl Flow {
    /// Whether a press here lands on an item itself, where it picks the item up, rather than on
    /// blank space, where it starts a band.
    fn grabs_item(&self, app: &impl Source, at: (f32, f32), window: &Window) -> bool {
        if self.is_heading(at) {
            return true;
        }
        let Some(index) = self.item_at(at) else {
            return false;
        };

        let Some(cell) = self.item_box(index) else {
            return false;
        };
        let (x, y) = (at.0 - cell.left, at.1 - cell.top);
        (self.checks
            && crate::item_view::panel::hits_check(self.mode, cell.bottom - cell.top, x, y))
            || app.grabs(self, index, (x, y), window)
    }

    pub(crate) fn grabs_label(
        &self,
        index: usize,
        name: &str,
        fields: &[crate::item_view::ContentField],
        (x, y): (f32, f32),
        window: &Window,
    ) -> bool {
        if self.mode == FolderView::Tiles {
            return true;
        }
        if self.mode.spreads() {
            let edge = self
                .mode
                .icon_size(window.scale_factor())
                .unwrap_or_default();
            let center = self.cell * 0.5;
            if y < edge + 2. {
                return y >= 2. && (center - edge * 0.5..center + edge * 0.5).contains(&x);
            }
            let scale = window.scale_factor();
            let label = self.mode.label_width(scale);
            // The last line reaches a point further down.
            let height = folder_views::captions::line_height(scale);
            let down = y - edge - 2.;
            let mut line = (down / height).floor() as usize;
            let last = self
                .caption(index)
                .map_or(0, |wrap| wrap.lines().saturating_sub(1));
            if line == last + 1 && down < height * line as f32 + 1. {
                line = last;
            }
            let range = if let Some(wrap) = self.caption(index) {
                wrap.ranges(name).nth(line)
            } else {
                (line == 0).then_some(0..name.len())
            };
            return range.is_some_and(|r| {
                let ink = crate::list_text::measure(&name[r], scale).min(label);
                (x - center).abs() <= ink * 0.5 + INK_END
            });
        }
        if self.mode == FolderView::Content {
            let scale = window.scale_factor();
            return crate::item_view::content::grabs(
                name,
                fields,
                self.cell + folder_views::GRID_LEFT,
                self.checks,
                scale,
                (x, y),
            );
        }
        let label = if self.mode.small() {
            34. + self.mode.icon_size(window.scale_factor()).unwrap_or(16.)
        } else {
            folder_views::LIST_NAME
        };
        let x = x - crate::check_box::inset(self.checks);
        let line = 5. ..self.row - self.mode.row_gap() - 5.;
        (self.compact || line.contains(&y))
            && x >= 31.
            && x < label + crate::list_text::measure(name, window.scale_factor()) + INK_END
    }
}

/// A press on blank space, and the band it draws once it travels.
struct Band {
    view: EntityId,
    /// Where the press began, in window coordinates and in the list's content coordinates.
    press: Point<Pixels>,
    origin: (f32, f32),
    pointer: Point<Pixels>,
    started: bool,
    mode: crate::selection::BandMode,
    /// Immutable starting set for Ctrl- and Shift-drag.
    base: std::rc::Rc<BTreeSet<usize>>,
    rows_revision: u64,
    scrolling: bool,
}

#[derive(Default)]
struct ActiveBand(Option<Band>);

impl Global for ActiveBand {}

fn take_band(view: EntityId, cx: &mut App) -> Option<Band> {
    let active = cx.default_global::<ActiveBand>();
    if active.0.as_ref().is_none_or(|band| band.view != view) {
        return None;
    }
    let band = active.0.take();
    crate::motion::take_pointer(cx, false);
    band
}

fn put_band(band: Band, cx: &mut App) {
    crate::motion::take_pointer(cx, band.started);
    cx.default_global::<ActiveBand>().0 = Some(band);
}

/// The room for items in the list, and how far it is scrolled.
fn viewport(scroll: &ScrollHandle, layout: &Flow) -> (Bounds<Pixels>, Point<Pixels>) {
    let (before, after) = layout.overhang();
    let mut bounds = scroll.bounds();
    bounds.origin.x += px(before);
    bounds.size.width -= px(before + after);
    (bounds, scroll.offset())
}

fn to_content(at: Point<Pixels>, bounds: Bounds<Pixels>, offset: Point<Pixels>) -> (f32, f32) {
    (
        f32::from(at.x - bounds.left() - offset.x),
        f32::from(at.y - bounds.top() - offset.y),
    )
}

/// Selects what the band touches now.
fn reselect(app: &mut impl Source, band: &Band, layout: &Flow, scroll: &ScrollHandle) {
    if app.revision() != band.rows_revision {
        return;
    }
    let (bounds, offset) = viewport(scroll, layout);
    let pointer = to_content(band.pointer, bounds, offset);
    let touched = layout.banded(band.origin, pointer);
    let (selection, anchor) = band.mode.combine(&band.base, touched);
    app.band(selection, anchor, layout.item_at(band.origin));
}
/// How far to scroll the list this tick for a band held past its edge: down while the pointer
/// is below the list, up while it is above, faster the further out it is.
pub(crate) fn scroll_step(pointer: Point<Pixels>, bounds: Bounds<Pixels>) -> f32 {
    let beyond = if pointer.y > bounds.bottom() {
        f32::from(pointer.y - bounds.bottom())
    } else if pointer.y < bounds.top() {
        f32::from(pointer.y - bounds.top())
    } else {
        return 0.;
    };
    (beyond.signum() * (2. + beyond.abs() * 0.4)).clamp(-MAX_SCROLL_STEP, MAX_SCROLL_STEP)
}

/// Scrolls the list one tick under a band held past its edge, and reports whether to go on.
fn edge_step(list: bool, pointer: Point<Pixels>, bounds: Bounds<Pixels>) -> f32 {
    if list {
        scroll_step(
            point(pointer.y, pointer.x),
            Bounds::new(
                point(bounds.top(), bounds.left()),
                size(bounds.size.height, bounds.size.width),
            ),
        )
    } else {
        scroll_step(pointer, bounds)
    }
}

fn autoscroll_tick<T: Source>(
    app: &mut T,
    layout: &Flow,
    scroll: &ScrollHandle,
    cx: &mut Context<T>,
) -> bool {
    let Some(mut band) = take_band(cx.entity_id(), cx) else {
        return false;
    };
    let (bounds, offset) = viewport(scroll, layout);
    let horizontal = layout.list();
    let step = edge_step(horizontal, band.pointer, bounds);
    let reach = f32::from(if horizontal {
        scroll.max_offset().x
    } else {
        scroll.max_offset().y
    })
    .max(0.);
    let current = -f32::from(if horizontal { offset.x } else { offset.y });
    let next = (current + step).clamp(0., reach);
    if !band.started || step == 0. || next == current {
        band.scrolling = false;
        put_band(band, cx);
        return false;
    }
    scroll.set_offset(if horizontal {
        point(px(-next), offset.y)
    } else {
        point(offset.x, px(-next))
    });
    reselect(app, &band, layout, scroll);
    put_band(band, cx);
    cx.notify();
    true
}

fn start_autoscroll<T: Source>(layout: Flow, scroll: ScrollHandle, cx: &mut Context<T>) {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(SCROLL_TICK).await;
            let going = this
                .update(cx, |app, cx| autoscroll_tick(app, &layout, &scroll, cx))
                .unwrap_or(false);
            if !going {
                break;
            }
        }
    })
    .detach();
}

/// The band's layer over the item list. It fills the list's box, paints the band over the items
/// and listens for the presses that start one. Its hitbox blocks nothing, so the rows under it
/// keep their hover and clicks, while anything drawn over the list, such as a menu, hides it.
pub(crate) fn layer<T: Source>(
    view: WeakEntity<T>,
    scroll: ScrollHandle,
    flow: Flow,
) -> AnyElement {
    let layout = flow;
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, cx| {
            paint_band(view.entity_id(), bounds, &scroll, window, cx);
            listen(view, layout, scroll, hitbox, window);
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

fn paint_band(
    id: EntityId,
    bounds: Bounds<Pixels>,
    scroll: &ScrollHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(band) = cx
        .try_global::<ActiveBand>()
        .and_then(|active| active.0.as_ref())
        .filter(|band| band.view == id && band.started)
    else {
        return;
    };
    let offset = scroll.offset();
    let origin = point(
        bounds.left() + px(band.origin.0) + offset.x,
        bounds.top() + px(band.origin.1) + offset.y,
    );
    let top_left = point(origin.x.min(band.pointer.x), origin.y.min(band.pointer.y));
    let bottom_right = point(origin.x.max(band.pointer.x), origin.y.max(band.pointer.y));
    // The outline is one device pixel at every scale, like the item selection rings.
    let hairline = px(1. / window.scale_factor());
    let rect = Bounds::new(
        top_left,
        size(
            (bottom_right.x - top_left.x).max(hairline),
            (bottom_right.y - top_left.y).max(hairline),
        ),
    );
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        window.paint_quad(band_quad(rect, window));
    });
}

/// The band Explorer draws: the system highlight blue for its edge, a deeper blue at about a
/// third for its fill, in a box with square corners. Its edge is one device pixel at any scale,
/// like the item selection rings.
pub(crate) fn band_quad(rect: Bounds<Pixels>, window: &Window) -> PaintQuad {
    let hairline = px(1. / window.scale_factor());
    let theme = Theme::for_window(window);
    let (fill, edge) = if theme.contrast() {
        (theme.selected << 8 | FILL & 0xFF, theme.selected)
    } else {
        (FILL, EDGE)
    };
    quad(
        rect,
        px(0.),
        rgba(fill),
        hairline,
        rgb(edge),
        BorderStyle::Solid,
    )
}

fn listen<T: Source>(
    view: WeakEntity<T>,
    layout: Flow,
    scroll: ScrollHandle,
    hitbox: Hitbox,
    window: &mut Window,
) {
    let id = view.entity_id();
    {
        let view = view.clone();
        let scroll = scroll.clone();
        let layout = layout.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble
                || event.button != MouseButton::Left
                || !hitbox.is_hovered_at(event.position, window)
            {
                return;
            }
            let Some(view) = view.upgrade() else {
                return;
            };
            let (bounds, offset) = viewport(&scroll, &layout);
            let origin = to_content(event.position, bounds, offset);
            let app = view.read(cx);
            if layout.grabs_item(app, origin, window) {
                return;
            }
            let band = Band {
                view: id,
                press: event.position,
                origin,
                pointer: event.position,
                started: false,
                mode: crate::selection::BandMode::new(
                    event.modifiers.control,
                    event.modifiers.shift,
                ),
                base: app.selection().snapshot(),
                rows_revision: app.revision(),
                scrolling: false,
            };
            put_band(band, cx);
        });
    }
    {
        let view = view.clone();
        let scroll = scroll.clone();
        let layout = layout.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            let Some(mut band) = take_band(id, cx) else {
                return;
            };
            // The button came up somewhere the window never heard it.
            if event.pressed_button != Some(MouseButton::Left) {
                window.refresh();
                return;
            }
            // The press is the band's from here on: rows under the pointer neither light up nor
            // pick up the item whose blank part was pressed.
            cx.stop_propagation();
            band.pointer = event.position;
            if !band.started && (event.position - band.press).magnitude() <= THRESHOLD {
                put_band(band, cx);
                return;
            }
            if !band.started {
                if let Some(pane) = view.upgrade() {
                    window.focus(&pane.read(cx).focus().clone(), cx);
                }
                band.started = true;
            }
            let _ = view.update(cx, |app, cx| {
                reselect(app, &band, &layout, &scroll);
                if !band.scrolling
                    && edge_step(layout.list(), band.pointer, viewport(&scroll, &layout).0) != 0.
                {
                    band.scrolling = true;
                    start_autoscroll(layout.clone(), scroll.clone(), cx);
                }
                cx.notify();
            });
            put_band(band, cx);
        });
    }
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
        if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
            return;
        }
        if let Some(mut band) = take_band(id, cx)
            && band.started
        {
            band.pointer = event.position;
            // A band is not a click: the pane must not clear what it selected, nor the row it
            // ended on take the selection for itself.
            cx.stop_propagation();
            let _ = view.update(cx, |app, cx| {
                reselect(app, &band, &layout, &scroll);
                cx.notify();
            });
        }
    });
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn band_held_past_an_edge_scrolls_faster_further_out() {
        let bounds = Bounds::new(point(px(0.), px(100.)), size(px(500.), px(400.)));
        assert_eq!(scroll_step(point(px(10.), px(300.)), bounds), 0.);
        let near = scroll_step(point(px(10.), px(510.)), bounds);
        let far = scroll_step(point(px(10.), px(600.)), bounds);
        assert!(near > 0. && far > near);
        assert!(scroll_step(point(px(10.), px(90.)), bounds) < 0.);
        assert_eq!(
            scroll_step(point(px(10.), px(5000.)), bounds),
            MAX_SCROLL_STEP
        );
    }
}
