//! A trail is one keyboard stop. Each label and its adjoining drop
//! button share a focus rectangle, with independent pointer targets.
use crate::{
    fluent::Theme,
    flyout::{Desktop, Placement},
    focus,
    motion::Look,
};
use gpui::{
    App, Bounds, Div, InteractiveElement, ParentElement, Pixels, Point, Rgba, Size, Stateful,
    StatefulInteractiveElement, Styled, Window, div, point, prelude::FluentBuilder as _, px, rgb,
    size,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Activate,
    Expand,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Root,
    Segment,
    Overflow,
}

/// Reserve blank space after the clipped trail for entering an address, to the field's edge.
pub(crate) const EDIT_INSET: f32 = 28.;
/// Before the trail, from the field's edge.
pub(crate) const START: f32 = 2.;

/// The arrow after a name, and the larger one after the mark at the start.
pub(crate) const ARROW: f32 = 24.;
const ROOT_ARROW: f32 = 26.;
const ROOT_ARROW_GAP: f32 = 1.;
const HEIGHT: f32 = 24.;
/// A name's line, and what is above it: two points, or the pixel below where they end in half
/// of one.
pub(crate) const NAME_LINE: f32 = 18.4;
pub(crate) const NAME_TOP: f32 = 1.9;
pub(crate) const ARROW_GLYPH: f32 = 12.;
const CORNER: f32 = 4.;
/// Before the mark at the start, in two margins, the mark, and what is after it.
pub(crate) const MARK_BEFORE: [f32; 2] = [10., 1.];
pub(crate) const MARK: f32 = 16.;
pub(crate) const MARK_AFTER: f32 = 8.;
/// All that is before the first name.
pub(crate) const ROOT: [f32; 6] = [
    MARK_BEFORE[0],
    MARK_BEFORE[1],
    MARK,
    MARK_AFTER,
    ROOT_ARROW_GAP,
    ROOT_ARROW,
];
/// Before the words of a name, and after them.
pub(crate) const BEFORE: f32 = 9.;
pub(crate) const AFTER: f32 = 8.;
/// The dots that stand in for the names there is no room for. They are set like a name.
pub(crate) const PARENTS: f32 = 14.;
/// Above them, in two margins.
pub(crate) const PARENTS_TOP: [f32; 2] = [2., 2.];

/// Above an arrow. `over` is how much higher than the trail its row is, whose middle an arrow
/// keeps to, on the lower pixel where that is between two.
pub(crate) fn arrow_top(over: f32, scale: f32) -> f32 {
    (((HEIGHT - ARROW_GLYPH + over) / 2. * scale) - 0.01).ceil() / scale
}

/// The looks of a name and of the arrow after it. While the pointer is on one of them, the
/// other is outlined, so that both read as one button.
#[derive(Clone, Copy)]
pub(crate) struct Pair {
    pub name: Look,
    pub arrow: Look,
    /// Whether the list of the arrow is showing.
    pub open: bool,
}

impl Pair {
    /// Fill, edge and ink of one half, from how it and the other half look.
    fn half(own: Look, other: Look, theme: Theme) -> (Option<Rgba>, Option<Rgba>, Rgba) {
        let fill = |look| match look {
            Look::Rest => None,
            look => Some(theme.subtle(look == Look::Held)),
        };
        let held = own == Look::Held || other == Look::Held;
        let ink = if held {
            theme.second_ink()
        } else {
            rgb(theme.text)
        };
        (fill(own), fill(other).filter(|_| own == Look::Rest), ink)
    }

    /// The name's half. It is square where the arrow follows.
    pub(crate) fn name(self, name: Stateful<Div>, alone: bool, theme: Theme) -> Stateful<Div> {
        let (fill, edge, ink) = Self::half(self.name, self.arrow, theme);
        let right = px(if alone { CORNER } else { 0. });
        name.h(px(HEIGHT))
            .rounded_l(px(CORNER))
            .rounded_r(right)
            .text_color(ink)
            .when_some(fill, |half, fill| half.bg(fill))
            .when_some(edge, |half, edge| half.child(outline(edge, CORNER, 0.)))
    }

    /// The arrow's half, or the whole of the arrow after the mark.
    pub(crate) fn arrow(
        self,
        arrow: Stateful<Div>,
        root: bool,
        top: f32,
        theme: Theme,
    ) -> Stateful<Div> {
        let (fill, edge, ink) = Self::half(self.arrow, self.name, theme);
        // An arrow whose list is open stands by itself.
        let fill = fill.or(self.open.then(|| theme.subtle(true)));
        let left = if root || self.open { CORNER } else { 0. };
        arrow
            .flex_none()
            .flex()
            .items_start()
            .justify_center()
            .pt(px(top))
            .w(px(if root { ROOT_ARROW } else { ARROW }))
            .h(px(HEIGHT))
            .when(root, |arrow| arrow.ml(px(ROOT_ARROW_GAP)))
            .rounded_l(px(left))
            .rounded_r(px(CORNER))
            .text_color(ink)
            .when_some(fill, |half, fill| half.bg(fill))
            .when_some(edge.filter(|_| !root), |half, edge| {
                half.child(outline(edge, 0., CORNER))
            })
    }

    pub(crate) fn ink(self, theme: Theme) -> Rgba {
        Self::half(self.arrow, self.name, theme).2
    }
}

/// Inside the bounds of a half, without moving what the half has in it.
fn outline(edge: Rgba, left: f32, right: f32) -> Div {
    div()
        .absolute()
        .inset_0()
        .border_1()
        .border_color(edge)
        .rounded_l(px(left))
        .rounded_r(px(right))
}

/// Where the list of a drop button goes. Each button is as tall as Explorer's to it, whatever
/// it draws. A folder's list starts with its arrow, and that of the parents is centred.
pub(crate) fn menu_place(
    part: Part,
    button: Bounds<Pixels>,
    list: Size<Pixels>,
    desktop: &Desktop,
    window: &Window,
) -> Point<Pixels> {
    let height = px(24.);
    let mut anchor = Bounds::new(
        point(button.left(), button.center().y - height * 0.5),
        size(button.size.width, height),
    );
    if part == Part::Overflow {
        return desktop
            .spot(window, anchor, list, Placement::BelowMiddle)
            .origin;
    }
    // The list has a border of its own outside of what it fills.
    let border = px(1.);
    anchor.origin.x += if part == Part::Root { px(0.) } else { -border };
    let whole = size(list.width + border * 2., list.height + border * 2.);
    let at = desktop.spot(window, anchor, whole, Placement::BelowStart);
    at.origin + point(border, border)
}

/// How far the ring reaches past a name and its arrow, on all sides.
const REACH: f32 = 3.;

/// A trail that has its dots cuts the ring at the height of its names. A whole one doesn't.
fn ring(
    part: Part,
    whole: bool,
    theme: Theme,
) -> impl FnOnce(gpui::StyleRefinement) -> gpui::StyleRefinement {
    let lines = focus::inset_bands(theme);
    // What the item gains it gives back around it, so the trail stays where it is.
    move |style| {
        match part {
            Part::Root => style.rounded(px(focus::CORNER + 1.)),
            Part::Overflow => style
                .rounded(px(focus::CORNER))
                .mr(px(-REACH))
                .pr(px(REACH)),
            Part::Segment => {
                let style = style
                    .rounded(px(focus::CORNER))
                    .mx(px(-REACH))
                    .px(px(REACH));
                if whole {
                    style.h_auto().my(px(-REACH)).py(px(REACH))
                } else {
                    style
                }
            }
        }
        .shadow(lines)
    }
}

pub(crate) fn item(
    row: &focus::Row,
    position: usize,
    part: Part,
    whole: bool,
    label: impl Into<gpui::SharedString>,
    theme: Theme,
    act: impl Fn(Action, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let item = div()
        .id(("breadcrumb-part", position))
        .role(gpui::Role::Group)
        .aria_label(label)
        .flex()
        .items_center()
        .flex_none()
        .rounded(px(7.))
        .focus_visible(ring(part, whole, theme))
        .on_key_down(move |event, window, cx| {
            if event.keystroke.modifiers.modified() {
                return;
            }
            let action = match event.keystroke.key.as_str() {
                "down" if part != Part::Overflow => Action::Expand,
                "enter" | "space" if part == Part::Overflow => Action::Expand,
                "enter" | "space" => Action::Activate,
                _ => return,
            };
            cx.stop_propagation();
            act(action, window, cx);
        });
    // Label and arrow have separate pointer rectangles but share a keyboard outline.
    let item = match part {
        Part::Root => item.h(px(32.)),
        Part::Overflow | Part::Segment => item.h(px(HEIGHT)),
    };
    row.arrow_item(item, position)
}
