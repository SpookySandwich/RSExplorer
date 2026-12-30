//! A sentence in the middle of a pane that has nothing else to show.
use crate::{fluent::Theme, list_text};
use gpui::{
    Div, InteractiveElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, div, prelude::FluentBuilder, px,
};

/// The room either side of the sentence.
const INSET: f32 = 22.;
/// The empty room above the sentence, which is centred along with it: this, and
/// one pixel more.
const ABOVE: f32 = 11.;
/// From the sentence to a button under it, in pixels at every scale.
const BELOW: f32 = 13.;

pub(crate) fn below(scale: f32) -> gpui::Pixels {
    px(BELOW / scale)
}

/// The sentence in the file list's own type, for a parent that centres it. The
/// lines of a long one are set to the left, in a block as wide as the longest.
pub(crate) fn sentence(text: &str, width: f32, theme: Theme, paper: u32, window: &Window) -> Div {
    let scale = window.scale_factor();
    let room = (width - 2. * INSET).max(1.);
    let pitch = list_text::line_height(scale);
    let mut lines = Vec::new();
    let mut block: f32 = 0.;
    if let Some(mut measure) = list_text::Measurer::new(scale) {
        let mut rest = text;
        while !rest.is_empty() {
            let end = measure.line_end(rest, room);
            let next = list_text::next_line(rest, end);
            // The space a line breaks at counts, as far as there is room.
            block = block.max(measure.width(&rest[..next]).min(room));
            lines.push(SharedString::from(rest[..end].to_owned()));
            rest = &rest[next..];
        }
    }
    div()
        .flex()
        .flex_col()
        .flex_none()
        .items_start()
        .when(lines.len() > 1, |sentence| {
            sentence.w(px(block + 2. * INSET))
        })
        .px(px(INSET))
        .pt(px(ABOVE + 1. / scale))
        .child(
            // A screen reader hears the sentence as a whole, not line by line.
            div()
                .id("pane-message")
                .role(Role::Label)
                // Windows is given a label's value as its name.
                .aria_value(SharedString::from(text.to_owned()))
                .flex()
                .flex_col()
                .flex_none()
                .items_start()
                .children(lines.into_iter().map(|line| {
                    div()
                        .flex()
                        .flex_none()
                        .h(px(pitch))
                        .child(list_text::label(line, f32::MAX, theme.text, paper))
                })),
        )
}
