//! Wrapping information cards and illustrated empty states.
use crate::{
    fluent::Theme,
    icons::{Icon, icon},
};
use gpui::{
    InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, div, px, rgb,
};

/// A line of 14-point text is 18.62 points high in XAML, and begins on a whole pixel. Two of them
/// have the same room at every scale.
pub(crate) fn card(theme: Theme, message: impl Into<SharedString>, scale: f32) -> impl IntoElement {
    let line = (18.62 * scale).floor() / scale;
    let lead = 19. - line;
    div()
        .flex()
        .items_center()
        .flex_none()
        .w_full()
        .min_w_0()
        .gap(px(12.))
        .p(px(12.))
        .rounded(px(4.))
        .border_1()
        .border_color(rgb(if theme.dark() && !theme.contrast() {
            0x292929
        } else {
            theme.divider
        }))
        .child(icon(Icon::Info, 16., rgb(theme.card_caption())))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_size(px(14.))
                .line_height(px(line))
                .py(px(lead))
                .text_color(rgb(theme.text))
                .child(message.into()),
        )
}

/// Empty lists have one accessible status with a title and optional
/// supporting text. Keep both labels in the viewport as the pane narrows. XAML puts them on whole
/// pixels, which is half a point higher at 96 DPI than above it.
pub(crate) fn empty(
    id: &'static str,
    title: &'static str,
    help: Option<&'static str>,
    scale: f32,
    illustration: impl FnOnce(f32) -> gpui::AnyElement,
) -> impl IntoElement {
    let line = || {
        div()
            .w_full()
            .max_w(px(360.))
            .whitespace_normal()
            .line_height(px(20.))
    };
    div()
        .id(id)
        .role(gpui::Role::Status)
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .text_center()
        .w_full()
        .min_w_0()
        .py(px(28.))
        .px(px(10.))
        .text_size(px(crate::text_mode::CAPTION_SIZE))
        .child(illustration(148.))
        .child(
            line()
                .mt(px(if scale <= 1. { -2.5 } else { -2. }))
                .font_weight(gpui::FontWeight::BOLD)
                .child(title),
        )
        .children(help.map(|help| line().child(help)))
}
