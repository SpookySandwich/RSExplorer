//! A row checkbox keeps the same input area when its ink is hidden. The
//! selection gutter, the pointer target, and the theme artwork are different
//! widths. Only the gutter participates in text and column measurements.
use crate::theme_glyph::{Glyph, Interaction};
use gpui::{
    App, ClickEvent, Div, InteractiveElement, MouseButton, ParentElement, Role, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Toggled, Window, div, px,
};

pub(crate) const WIDTH: f32 = 17.;
pub(crate) const GUTTER: f32 = 15.;
pub(crate) fn inset(enabled: bool) -> f32 {
    if enabled { GUTTER } else { 0. }
}

pub(crate) const ROW: &str = "checkable-row";
const CONTROL: &str = "check-box";

pub(crate) enum Choice {
    All(bool),
    Item(bool),
}

pub(crate) fn host(row: Stateful<Div>, slot: impl gpui::IntoElement) -> Stateful<Div> {
    row.group(ROW).child(slot)
}

pub(crate) fn check_box(
    label: impl Into<SharedString>,
    choice: Choice,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let checked = match choice {
        Choice::All(value) | Choice::Item(value) => value,
    };
    // Keep the target alive on the first frame of a move + click. Put only
    // the mark under the row hover rule and let wheel input reach the list.
    let mut mark = div().size_full().relative();
    if matches!(choice, Choice::Item(false)) {
        mark = mark.invisible().group_hover(ROW, |s| s.visible());
    }
    for state in [Interaction::Rest, Interaction::Hot, Interaction::Pressed] {
        let layer = div()
            .id(("check-state", state as usize))
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .child(Glyph::Check { checked, state });
        let layer = match state {
            Interaction::Rest => layer.group_hover(CONTROL, |s| s.invisible()),
            Interaction::Hot => layer
                .invisible()
                .group_hover(CONTROL, |s| s.visible())
                .group_active(CONTROL, |s| s.invisible()),
            Interaction::Pressed => layer.invisible().group_active(CONTROL, |s| s.visible()),
        };
        mark = mark.child(layer);
    }
    div()
        .id("select-checkbox")
        .group(CONTROL)
        .role(Role::CheckBox)
        .aria_label(label)
        .aria_toggled(if checked {
            Toggled::True
        } else {
            Toggled::False
        })
        .size(px(WIDTH))
        .flex_none()
        .child(mark)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |event, window, cx| {
            cx.stop_propagation();
            click(event, window, cx);
        })
}
