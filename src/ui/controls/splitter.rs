//! Shared sizing and drag handling for the three panes and header dividers.
use std::{cell::Cell, rc::Rc};

use gpui::{
    App, DispatchPhase, Div, ElementId, InteractiveElement, MouseButton, MouseMoveEvent,
    MouseUpEvent, ParentElement, Stateful, StatefulInteractiveElement, Styled, Window, canvas, div,
    px, rgb,
};

pub(crate) const LEADING_GUTTER: f32 = 4.;
pub(crate) const TRAILING_GUTTER: f32 = 3.;
// Explorer's file pane is allowed to shrink more when the other
// columns cannot give up any more space. These are logical widths.
const MIN_CENTER: f32 = 132.;
const CENTER_WITH_SIDE: f32 = 205.;
const SIDE_COLLAPSE: f32 = 299.;
const TREE_WITH_SIDE: f32 = 129.;
const MIN_RAIL: f32 = 124.;
/// A window that leaves the tree less than this shows none.
const LEAST_TREE: f32 = 56.;
const MIN_SIDE: f32 = 220.;
const MAX_SIDE: f32 = 720.;
pub(crate) const RAIL: f32 = 383.;
pub(crate) const DETAILS: f32 = 407.;
pub(crate) const PREVIEW: f32 = DETAILS;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Side {
    #[default]
    Closed,
    Details,
    Preview,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pane {
    Rail,
    Details,
    Preview,
}

impl Side {
    fn pane(self) -> Option<Pane> {
        match self {
            Self::Closed => None,
            Self::Details => Some(Pane::Details),
            Self::Preview => Some(Pane::Preview),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Preferences {
    pub(crate) rail: Option<f32>,
    pub(crate) details: Option<f32>,
    pub(crate) preview: Option<f32>,
    pub(crate) hidden: bool,
    pub(crate) priority: Option<Pane>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Layout {
    pub(crate) rail: f32,
    pub(crate) center: f32,
    pub(crate) side: f32,
}

/// All navigation, keyboard focus and painting in one window use this
/// measurement. A resize can compress a pane without changing the saved
/// divider positions. Repainting the same size must not compress it again.
#[derive(Default)]
pub(crate) struct State(Cell<Option<Measurement>>);

#[derive(Clone, Copy)]
struct Measurement {
    width: f32,
    height: f32,
    preferences: Preferences,
    end: Side,
    layout: Layout,
}

impl State {
    pub(crate) fn measure(
        &self,
        width: f32,
        height: f32,
        preferences: Preferences,
        end: Side,
    ) -> Layout {
        let mut retained = 0.;
        if let Some(last) = self.0.get() {
            if last.end == end && last.preferences == preferences {
                if last.width == width && last.height == height {
                    return last.layout;
                }
                // During a two-axis resize Explorer can also contract the
                // list from 205 to 132, then the tree. Use the live width
                // here, including any compression on the preceding frame.
                if last.height != height && last.width != width {
                    retained = last.layout.side - (CENTER_WITH_SIDE - MIN_CENTER);
                }
            } else if last.end != end && end != Side::Closed {
                // A deliberate request to open a pane should take effect
                // even if a passive horizontal resize would tuck it away.
                retained = preferences.request(end) - (CENTER_WITH_SIDE - MIN_CENTER);
            }
        }
        let layout = preferences.fit(width, end, retained);
        self.0.set(Some(Measurement {
            width,
            height,
            preferences,
            end,
            layout,
        }));
        layout
    }
}

impl Preferences {
    fn request(self, end: Side) -> f32 {
        match end {
            Side::Closed => return 0.,
            Side::Details => self.details.unwrap_or(DETAILS),
            Side::Preview => self.preview.unwrap_or(PREVIEW),
        }
        .clamp(MIN_SIDE, MAX_SIDE)
        .floor()
    }

    fn fit(self, width: f32, end: Side, retained: f32) -> Layout {
        let width = width.max(0.);
        let tree = !self.hidden && width >= LEADING_GUTTER + MIN_CENTER + LEAST_TREE;
        let available = width - if tree { LEADING_GUTTER } else { 0. };
        let rail = if tree {
            self.rail.unwrap_or(RAIL).clamp(MIN_RAIL, MAX_SIDE).floor()
        } else {
            0.
        };
        let request = self.request(end);
        if request > 0. {
            let space = available - TRAILING_GUTTER;
            let min_rail = if tree { rail.min(TREE_WITH_SIDE) } else { 0. };
            let mut side = (space - rail - CENTER_WITH_SIDE).max(retained).min(request);
            if self.priority == end.pane() {
                // Preserve a divider the user explicitly positioned.
                side = request.min(space - min_rail - MIN_CENTER);
            } else if self.priority == Some(Pane::Rail) {
                side = (space - rail - MIN_CENTER).min(request);
            }
            let side = side.floor();
            if side >= request.min(SIDE_COLLAPSE) && space - side >= MIN_CENTER + min_rail {
                let rail = rail.min((space - side - MIN_CENTER).floor());
                return Layout {
                    rail,
                    center: space - rail - side,
                    side,
                };
            }
        }
        let rail = rail.min((available - MIN_CENTER).max(0.).floor());
        Layout {
            rail,
            center: available - rail,
            side: 0.,
        }
    }

    #[cfg(test)]
    fn layout(self, width: f32, end: Side) -> Layout {
        self.fit(width, end, 0.)
    }

    pub(crate) fn resize(
        &mut self,
        leading: bool,
        before: Layout,
        end: Side,
        requested: Option<f32>,
    ) {
        let pane = if leading {
            Pane::Rail
        } else if let Some(pane) = end.pane() {
            pane
        } else {
            return;
        };
        let Some(requested) = requested else {
            match pane {
                Pane::Rail => self.rail = None,
                Pane::Details => self.details = None,
                Pane::Preview => self.preview = None,
            }
            if self.priority == Some(pane) {
                self.priority = None;
            }
            return;
        };
        let total = before.center + before.rail + before.side;
        if leading {
            let limit = total - MIN_CENTER - before.side.min(SIDE_COLLAPSE);
            let width = requested.min(limit).clamp(MIN_RAIL, MAX_SIDE).floor();
            if width == before.rail || limit < MIN_RAIL {
                return;
            }
            self.set_rail(width);
        } else {
            let limit = total - MIN_CENTER - before.rail.min(TREE_WITH_SIDE);
            let width = requested.min(limit).clamp(MIN_SIDE, MAX_SIDE).floor();
            if before.side == 0. || width == before.side || limit < MIN_SIDE {
                return;
            }
            self.set_side(width, end == Side::Details);
        }
        self.priority = Some(pane);
    }

    pub(crate) fn set_rail(&mut self, width: f32) {
        self.rail = Some(width.clamp(MIN_RAIL, MAX_SIDE));
    }

    pub(crate) fn set_side(&mut self, width: f32, details: bool) {
        let field = if details {
            &mut self.details
        } else {
            &mut self.preview
        };
        *field = Some(width.clamp(MIN_SIDE, MAX_SIDE));
    }
}

#[derive(Clone, Copy)]
struct Drag {
    origin: f32,
    start: f32,
    last: f32,
}

/// A divider owns its whole gesture. Pointer travel outside a narrow hit target is
/// essential for resizing; the release must also be observed outside this element.
pub(crate) fn grip(
    id: impl Into<ElementId>,
    value: f32,
    window: &mut Window,
    cx: &mut App,
    on_resize: impl Fn(f32, bool, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id = id.into();
    let state = window.use_keyed_state(id.clone(), cx, |_, _| Rc::new(Cell::new(None::<Drag>)));
    let down = state.read(cx).clone();
    let moved = down.clone();
    let up = down.clone();
    let on_resize = Rc::new(on_resize);
    let reset = on_resize.clone();
    let release = on_resize.clone();
    div()
        .id(id)
        .flex_none()
        .relative()
        .h_full()
        .cursor(gpui::CursorStyle::ResizeColumn)
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            cx.stop_propagation();
            if event.click_count == 2 {
                down.set(None);
                reset(value, true, window, cx);
            } else {
                let origin = event.position.x.into();
                down.set(Some(Drag {
                    origin,
                    start: value,
                    last: origin,
                }));
            }
        })
        .child(
            canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        let Some(drag) = moved.get() else { return };
                        if event.pressed_button != Some(MouseButton::Left) {
                            moved.set(None);
                            return;
                        }
                        cx.stop_propagation();
                        let last = f32::from(event.position.x);
                        if last != drag.last {
                            moved.set(Some(Drag { last, ..drag }));
                            on_resize(drag.start + (last - drag.origin), false, window, cx);
                        }
                    });
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                            return;
                        }
                        let Some(drag) = up.take() else { return };
                        cx.stop_propagation();
                        let last = f32::from(event.position.x);
                        if last != drag.last {
                            release(drag.start + (last - drag.origin), false, window, cx);
                        }
                    });
                },
            )
            .absolute()
            .size_full(),
        )
}

/// The space between two panes, with a line in it. It is one pixel of the screen from the pane
/// before it at every scale.
pub(crate) fn gutter(
    grip: Stateful<Div>,
    leading: bool,
    theme: crate::fluent::Theme,
    scale: f32,
) -> Stateful<Div> {
    let pixel = 1. / scale;
    let stripes = [
        (theme.rail_edge, 1.),
        (theme.window, pixel),
        (theme.content_divider(), 1.),
        (theme.window, 2. - pixel),
    ];
    let stripes = &stripes[usize::from(!leading)..];
    // Only the one between two panes is a control of its own. A heading's belongs to the heading.
    grip.role(gpui::Role::Splitter)
        .flex()
        .w(px(stripes.iter().map(|(_, width)| width).sum()))
        .children(
            stripes
                .iter()
                .map(|&(color, width)| div().flex_none().w(px(width)).h_full().bg(rgb(color))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_size(actual: Layout, rail: f32, center: f32, side: f32) {
        assert_eq!(
            (actual.rail, actual.center, actual.side),
            (rail, center, side)
        );
    }

    #[test]
    fn width_and_corner_resizing_match_explorer() {
        let state = State::default();
        let p = Preferences::default();
        let resize = |w, h| state.measure(w, h, p, Side::Details);
        // Only the width changes. A hidden side pane needs no gutter.
        assert_size(resize(1387., 894.), 383., 590., 407.);
        assert_size(resize(1002., 894.), 383., 205., 407.);
        assert_size(resize(1000., 894.), 383., 205., 405.);
        assert_size(resize(894., 894.), 383., 205., 299.);
        assert_size(resize(893., 894.), 383., 506., 0.);
        assert_size(resize(843., 894.), 383., 456., 0.);
        assert_size(resize(514., 894.), 378., 132., 0.);
        assert_size(resize(1387., 894.), 383., 590., 407.);

        // Changing both dimensions preserves a compressed pane until
        // the tree is at its minimum. A repaint is not another resize.
        for _ in 0..3 {
            assert_size(resize(843., 624.), 370., 132., 334.);
        }
        assert_size(resize(844., 624.), 383., 457., 0.);
        assert_size(resize(1387., 894.), 383., 590., 407.);
        assert_size(resize(602., 626.), 129., 132., 334.);
        assert_size(resize(1387., 894.), 383., 590., 407.);
        assert_size(resize(601., 626.), 383., 214., 0.);
        // Base the next frame on the actual width, even when the request
        // was for a wider pane.
        assert_size(resize(995., 626.), 383., 205., 400.);
        assert_size(resize(843., 638.), 377., 132., 327.);
        assert_size(resize(1387., 894.), 383., 590., 407.);
    }

    #[test]
    fn panes_never_cover_the_list_or_forget_preferred_sizes() {
        for rail in [None, Some(124.), Some(411.), Some(720.)] {
            for hidden in [false, true] {
                let panes = Preferences {
                    rail,
                    hidden,
                    ..Default::default()
                };
                for width in [
                    124., 137., 220., 500., 610., 719., 720., 796., 1080., 1384., 2000.,
                ] {
                    for end in [Side::Closed, Side::Details, Side::Preview] {
                        let layout = panes.layout(width, end);
                        assert!(layout.center >= MIN_CENTER.min(width));
                        let gutters = if layout.rail > 0. { LEADING_GUTTER } else { 0. }
                            + if layout.side > 0. {
                                TRAILING_GUTTER
                            } else {
                                0.
                            };
                        assert_eq!(layout.rail + layout.center + layout.side + gutters, width);
                    }
                }
            }
        }
        assert_eq!(
            Preferences::default().layout(1387., Side::Closed).center,
            1000.
        );
    }

    #[test]
    fn a_drag_starts_at_the_visible_width_without_saving_invisible_travel() {
        for end in [Side::Details, Side::Preview] {
            let mut p = Preferences::default();
            let mut size = p.layout(950., end);
            assert_size(size, 383., 205., 355.);
            for dx in [1., 8., 20., 50., 90.] {
                p.resize(true, size, end, Some(383. + dx));
                size = p.layout(950., end);
                assert_eq!(size.rail, 383. + dx);
            }
            assert_eq!(p.layout(1480., end).side, DETAILS);
            let side = size.side;
            p.resize(false, size, end, Some(side + 60.));
            assert_eq!(p.layout(950., end).side, side + 60.);
            assert_eq!(p.layout(1480., end).rail, 473.);
            p.resize(false, size, end, None);
            p.resize(true, size, end, None);
            assert_eq!(p, Preferences::default());
        }
        let mut p = Preferences::default();
        p.resize(true, p.layout(509., Side::Closed), Side::Closed, Some(800.));
        assert_eq!(p, Preferences::default());
        p.resize(
            false,
            p.layout(945., Side::Preview),
            Side::Preview,
            Some(800.),
        );
        assert_eq!(p.preview, Some(677.));
        assert_eq!(p.layout(1600., Side::Preview).side, 677.);
        assert_eq!(p.layout(1600., Side::Details).side, DETAILS);
    }
}
