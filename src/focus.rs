//! The keyboard focus ring, as Windows draws it.
//!
//! A control the keyboard has moved to wears two lines outside its own edge: a one-point dark
//! line hugging it, then a two-point band beyond that. Explorer shows the ring only while the
//! keyboard is what moved the focus, never for a control the pointer pressed, which is what
//! Div::focus_visible decides; nothing else about the ring belongs to the control that wears it.
//!
//! Both lines are shadows, and a shadow fills the shape it is cast from, so the ring also lays
//! down the surface the control sits on: a control with no fill of its own would otherwise show
//! the shadow's dark inside instead of only its edge. That surface is the one fact the ring
//! cannot work out for itself, so the control that asks for a ring says what it sits on.

use gpui::{BoxShadow, StyleRefinement, Styled, point, px, rgb};

use crate::fluent::Theme;

/// GPUI copies the tab flags from an explicitly tracked handle. The div's
/// tab_index only initializes a handle created by the div itself. Give each
/// control one stable keyboard stop when its view state is created.
pub(crate) fn tab_stop(cx: &gpui::App) -> gpui::FocusHandle {
    cx.focus_handle().tab_index(0).tab_stop(true)
}

/// A toolbar's enabled controls supply its tab order. Entering the group
/// this way follows overflow, disabled actions and page-specific commands.
pub(crate) struct Toolbar {
    scope: gpui::FocusHandle,
    pub trailing: gpui::FocusHandle,
    previous: std::cell::RefCell<Option<gpui::FocusHandle>>,
}

impl Toolbar {
    pub fn new(cx: &gpui::App) -> Self {
        Self {
            scope: cx.focus_handle(),
            trailing: tab_stop(cx),
            previous: Default::default(),
        }
    }

    /// Tab visits the main group once, then its trailing toggle. Arrows
    /// still traverse all enabled commands in their actual layout order.
    pub fn tab(&self, backwards: bool, window: &mut gpui::Window, cx: &mut gpui::App) -> bool {
        if self.trailing.is_focused(window) || !self.scope.contains_focused(window, cx) {
            return false;
        }
        if backwards {
            window.focus(&self.scope, cx);
            window.focus_prev(cx);
        } else {
            window.focus(&self.trailing, cx);
        }
        true
    }

    pub fn toggle(
        &self,
        root: &gpui::FocusHandle,
        fallback: &gpui::FocusHandle,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) {
        if self.scope.contains_focused(window, cx) {
            if let Some(previous) = self.previous.take() {
                window.focus(&previous, cx);
                if root.contains_focused(window, cx) {
                    return;
                }
            }
            window.focus(fallback, cx);
        } else {
            self.previous.replace(window.focused(cx));
            window.focus(&self.scope, cx);
            window.focus_next(cx);
        }
    }

    pub fn bind(&self, bar: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
        use gpui::InteractiveElement;
        arrows(bar.track_focus(&self.scope), &self.scope)
    }
}

/// Arrow navigation follows enabled buttons in actual layout order.
/// Keep focus in this group even when the first buttons are disabled.
pub(crate) fn arrows<E: gpui::InteractiveElement>(bar: E, scope: &gpui::FocusHandle) -> E {
    let scope = scope.clone();
    bar.on_key_down(move |event, window, cx| {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let before = window.focused(cx);
        match event.keystroke.key.as_str() {
            "left" => window.focus_prev(cx),
            "right" => window.focus_next(cx),
            _ => return,
        }
        if !scope.contains_focused(window, cx)
            && let Some(previous) = before
        {
            window.focus(&previous, cx);
        }
        cx.stop_propagation();
    })
}

/// How far the dark line reaches past the control's own edge, in points.
const LINE: f32 = 1.;
/// How far the band does, so the band shows two whole points outside the dark line.
pub(crate) const BAND: f32 = 3.;

/// Keep rounded outlines concentric. An ordinary drop shadow expands
/// the box but retains its corner radius. Enlarging the control's own
/// radius would also clip its selection border and its children.
pub(crate) fn rounded(
    control: gpui::AnyElement,
    radius: f32,
    theme: Theme,
    separator: u32,
) -> gpui::AnyElement {
    use gpui::{IntoElement, ParentElement, canvas, div, fill};
    let ring = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            for (spread, color) in [(BAND, theme.focus_band), (LINE, separator)] {
                window.paint_quad(
                    fill(bounds.dilate(px(spread)), rgb(color)).corner_radii(px(radius + spread)),
                );
            }
        },
    )
    .absolute()
    .inset_0();
    div()
        .relative()
        .flex_none()
        .child(ring)
        .child(control)
        .into_any_element()
}

/// The ring round a control the keyboard is on, ready for Div::focus_visible: ground is the
/// surface the control sits on, which a control with a fill of its own gives as that fill.
pub(crate) fn ring(theme: Theme, ground: u32) -> impl FnOnce(StyleRefinement) -> StyleRefinement {
    let lines = outer_bands(theme, theme.focus_line);
    move |style: StyleRefinement| style.bg(rgb(ground)).shadow(lines)
}

pub(crate) fn outer_bands(theme: Theme, separator: u32) -> Vec<BoxShadow> {
    let line = |color: u32, spread: f32| BoxShadow {
        color: rgb(color).into(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(spread),
        inset: false,
    };
    // Shadows paint in the order they are given, so the wide band goes first and the dark line
    // lies over its inner point.
    vec![line(theme.focus_band, BAND), line(separator, LINE)]
}

/// The same ring drawn inside the control's own edge, for a control that fills the row it sits
/// in: a bar as tall as its buttons has no room outside them, and Explorer rings those buttons
/// within their own box.
pub(crate) fn ring_inset(theme: Theme) -> impl FnOnce(StyleRefinement) -> StyleRefinement {
    let lines = inset_bands(theme);
    move |style: StyleRefinement| style.shadow(lines)
}

/// The ring by itself, for a control whose ring would lie under what comes after it, or which has
/// no fill for a ring to be drawn under. `reach` is how far it goes past `bounds`, to the sides
/// and up and down, and `radius` is the corner of its outer line.
pub(crate) fn paint_ring(
    bounds: gpui::Bounds<gpui::Pixels>,
    radius: f32,
    reach: (f32, f32),
    theme: Theme,
    window: &mut gpui::Window,
) {
    let mut line = |inwards: f32, width: f32, color: u32| {
        let (x, y) = (px(reach.0 - inwards), px(reach.1 - inwards));
        window.paint_quad(gpui::quad(
            gpui::Bounds::from_corners(
                bounds.origin - point(x, y),
                bounds.bottom_right() + point(x, y),
            ),
            px((radius - inwards).max(0.)),
            gpui::transparent_black(),
            px(width),
            rgb(color),
            gpui::BorderStyle::Solid,
        ));
    };
    line(0., BAND - LINE, theme.focus_band);
    line(BAND - LINE, LINE, theme.focus_line);
}

/// The corner of the ring round a button, whose own corner is three points less far out.
pub(crate) const CORNER: f32 = 8.;

/// The box a control has, and what it keeps free on each side of it.
#[derive(Clone, Copy, Default)]
pub(crate) struct Slot {
    pub width: f32,
    pub height: f32,
    pub top: f32,
    pub left: f32,
    pub right: f32,
}

/// The ring round a button that has room for it. A shadow would keep the button's own corner in
/// both lines, so the button grows by the ring instead, and takes as much from its margins: what
/// is in it and beside it stays where it is.
pub(crate) fn around(theme: Theme, slot: Slot) -> impl FnOnce(StyleRefinement) -> StyleRefinement {
    beside(theme, slot, BAND)
}

/// The same where the button is as high as the ring already, for as far as the ring reaches past
/// its sides.
pub(crate) fn beside(
    theme: Theme,
    slot: Slot,
    reach: f32,
) -> impl FnOnce(StyleRefinement) -> StyleRefinement {
    let lines = inset_bands(theme);
    move |style: StyleRefinement| {
        let style = style
            .w(px(slot.width + 2. * reach))
            .ml(px(slot.left - reach))
            .mr(px(slot.right - reach))
            .rounded(px(CORNER))
            .shadow(lines);
        if reach < BAND || slot.height == 0. {
            style
        } else {
            style
                .h(px(slot.height + 2. * reach))
                .mt(px(slot.top - reach))
                .mb(px(-reach))
        }
    }
}

/// Also used by composite controls that own one focus handle for several rows.
pub(crate) fn inset_bands(theme: Theme) -> Vec<BoxShadow> {
    let line = |color: u32, spread: f32| BoxShadow {
        color: rgb(color).into(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(spread),
        inset: true,
    };
    // Inset layers paint inward from the same edge. Paint the full depth
    // in the inner colour, then cover its outside with the wider band.
    vec![
        line(theme.focus_line, BAND),
        line(theme.focus_band, BAND - LINE),
    ]
}

/// One Tab stop for a horizontal set of related controls. The selected or
/// sorted item is the entry point. Arrows move inside this group without
/// falling out into the next toolbar or content pane.
#[derive(Clone, Default)]
pub(crate) struct Row(std::rc::Rc<std::cell::RefCell<Slots>>);
#[derive(Default)]
struct Slots {
    children: Vec<gpui::FocusHandle>,
    preferred: usize,
    last: Option<usize>,
}

fn step(key: &str, current: usize, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    Some(match key {
        "left" => current.saturating_sub(1),
        "right" => (current + 1).min(count - 1),
        "home" => 0,
        "end" => count - 1,
        _ => return None,
    })
}
impl Row {
    pub fn layout(&self, count: usize, preferred: usize, cx: &gpui::App) {
        let mut slots = self.0.borrow_mut();
        let preferred = preferred.min(count.saturating_sub(1));
        if slots.children.len() == count && slots.preferred == preferred {
            return;
        }
        slots.preferred = preferred;
        slots
            .children
            .resize_with(count, || cx.focus_handle().tab_index(0));
        for (i, child) in slots.children.iter_mut().enumerate() {
            *child = child.clone().tab_stop(i == preferred);
        }
    }

    pub fn handle(&self, index: usize) -> Option<gpui::FocusHandle> {
        self.0.borrow().children.get(index).cloned()
    }

    pub fn focused(&self, index: usize, window: &gpui::Window) -> bool {
        self.0
            .borrow()
            .children
            .get(index)
            .is_some_and(|h| h.is_focused(window))
    }

    pub fn target(&self, window: &gpui::Window) -> Option<gpui::FocusHandle> {
        let slots = self.0.borrow();
        slots
            .children
            .iter()
            .find(|h| h.is_focused(window))
            .or_else(|| slots.children.get(slots.preferred))
            .cloned()
    }

    /// Reveal the newly focused column once. The scrollbar remains usable
    /// even if its previous focus is scrolled completely out of view.
    pub fn reveal(
        &self,
        window: &gpui::Window,
        handle: &gpui::ScrollHandle,
        widths: impl Iterator<Item = f32>,
    ) {
        let mut slots = self.0.borrow_mut();
        let focused = slots.children.iter().position(|h| h.is_focused(window));
        if slots.last == focused {
            return;
        }
        slots.last = focused;
        let Some(index) = focused else {
            return;
        };
        crate::item_view::panel::reveal_column(handle, index, widths);
    }

    pub fn item(&self, item: gpui::Stateful<gpui::Div>, index: usize) -> gpui::Stateful<gpui::Div> {
        self.bind_item(item, index, true)
    }

    pub fn arrow_item(
        &self,
        item: gpui::Stateful<gpui::Div>,
        index: usize,
    ) -> gpui::Stateful<gpui::Div> {
        self.bind_item(item, index, false)
    }

    fn bind_item(
        &self,
        item: gpui::Stateful<gpui::Div>,
        index: usize,
        ends: bool,
    ) -> gpui::Stateful<gpui::Div> {
        use gpui::InteractiveElement;
        let Some(handle) = self.handle(index) else {
            return item;
        };
        let row = self.clone();
        item.track_focus(&handle).on_key_down(move |e, window, cx| {
            if e.keystroke.modifiers.modified() || !handle.is_focused(window) {
                return;
            }
            if !ends && matches!(e.keystroke.key.as_str(), "home" | "end") {
                return;
            }
            let target = {
                let slots = row.0.borrow();
                step(&e.keystroke.key, index, slots.children.len())
                    .and_then(|i| slots.children.get(i))
                    .cloned()
            };
            if let Some(target) = target {
                cx.stop_propagation();
                window.focus(&target, cx);
            }
        })
    }
}

/// A focused read-only pane scrolls without stealing navigation from its list.
pub(crate) fn scroll_keys(
    handle: &gpui::ScrollHandle,
    event: &gpui::KeyDownEvent,
    cx: &mut gpui::App,
) {
    if event.keystroke.modifiers.modified() {
        return;
    }
    let offset = handle.offset();
    let size = handle.bounds().size;
    let max = handle.max_offset();
    let mut next = offset;
    match event.keystroke.key.as_str() {
        "up" => next.y += px(24.),
        "down" => next.y -= px(24.),
        "pageup" => next.y += size.height - px(20.),
        "pagedown" | "space" => next.y -= size.height - px(20.),
        "home" => next.y = px(0.),
        "end" => next.y = -max.y,
        "left" => next.x += px(24.),
        "right" => next.x -= px(24.),
        _ => return,
    }
    next.x = next.x.clamp(-max.x, px(0.));
    next.y = next.y.clamp(-max.y, px(0.));
    handle.set_offset(next);
    cx.stop_propagation();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directional_navigation_stays_inside_the_row() {
        assert_eq!(step("left", 0, 4), Some(0));
        assert_eq!(step("right", 3, 4), Some(3));
        assert_eq!(step("right", 1, 4), Some(2));
        assert_eq!(step("home", 1, 4), Some(0));
        assert_eq!(step("end", 1, 4), Some(3));
        assert_eq!(step("end", 0, 0), None);
        assert_eq!(step("tab", 1, 4), None);
    }
}
