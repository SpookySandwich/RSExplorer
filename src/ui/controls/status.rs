//! Status bar mode switches use a distinct tile for each layout and the same
//! square target and single-device-pixel edge for active and inactive modes.
use crate::locale::{Text, tr};
use crate::{fluent::Theme, focus, selection};
use gpui::{
    App, ClickEvent, Div, InteractiveElement, IntoElement, ParentElement, Role, Stateful,
    StatefulInteractiveElement, Styled, Window, div, px, rgb, transparent_black,
};

pub(crate) const ICON: f32 = 16.;

/// Explorer's two square view switches set the height of the footer.
/// The 96 DPI targets are 24 device pixels, the 192 DPI targets 50.
fn height(scale: f32) -> f32 {
    if scale <= 1. { 24. } else { 25. }
}

/// Use the classic pane's hinted type and whole-pixel advances so that
/// separators stay aligned as counts change.
pub(crate) fn bar(theme: Theme, scale: f32) -> Stateful<Div> {
    div()
        .id("status-bar")
        .role(Role::Status)
        .aria_label(tr(Text::StatusBar))
        .flex()
        .flex_none()
        .h(px(height(scale)))
        .items_center()
        .gap(px(10.))
        .pl(px(14.))
        .pr(px(4.))
        .bg(rgb(theme.status))
        .text_size(px(12.))
        .text_color(rgb(theme.secondary_text))
}

/// What is read out, around the words that are drawn.
fn spoken(id: &'static str, text: String) -> Stateful<Div> {
    let text = gpui::SharedString::from(text);
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(text.clone())
        .aria_value(text)
        .flex()
        .items_center()
        .flex_none()
}

fn words(text: String, theme: Theme) -> impl IntoElement {
    crate::list_text::label(text.into(), 1024., theme.secondary_text, theme.status)
}

fn label(id: &'static str, text: String, theme: Theme) -> Stateful<Div> {
    spoken(id, text.clone()).child(words(text, theme))
}

fn field(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(tr(Text::PropertyField))
        .flex()
        .items_center()
}

pub(crate) fn count(text: String, theme: Theme) -> Stateful<Div> {
    field("status-property-field")
        .flex_none()
        .child(label("status-count", text, theme))
}

/// Two spaces divide the count from the size, for the eye and in the one text that is read out.
fn summary(description: &str, bytes: Option<&str>) -> String {
    match bytes {
        Some(size) => format!("{description}  {size}"),
        None => description.to_owned(),
    }
}

pub(crate) fn selection_summary(
    description: String,
    bytes: Option<String>,
    theme: Theme,
    scale: f32,
) -> Stateful<Div> {
    let space = crate::list_text::measure("  ", scale);
    let text = summary(&description, bytes.as_deref());
    field("status-selection-field")
        .min_w_0()
        .overflow_hidden()
        .child(
            spoken("status-selection", text)
                .gap(px(space))
                .child(words(description, theme))
                .children(bytes.map(|size| words(size, theme))),
        )
}

pub(crate) fn property(text: &'static str, theme: Theme) -> Div {
    div()
        .flex()
        .min_w_0()
        .items_center()
        .overflow_hidden()
        .child(label("status-property", text.to_owned(), theme))
}

pub(crate) fn mode(
    id: &'static str,
    label: &'static str,
    glyph: gpui::AnyElement,
    selected: bool,
    enabled: bool,
    window: &Window,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let theme = Theme::for_window(window);
    let face = if selected {
        theme.switch_fill
    } else {
        theme.status
    };
    let mut target = div()
        .id(id)
        .role(Role::RadioButton)
        .aria_label(label)
        .aria_selected(selected)
        .aria_toggled(if selected {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .flex()
        .flex_none()
        .size(px(height(window.scale_factor())))
        .items_center()
        .justify_center()
        .border(selection::hairline(window))
        .border_color(if selected {
            rgb(theme.switch_border)
        } else {
            transparent_black().into()
        })
        .bg(rgb(face))
        .child(
            div()
                .flex_none()
                .size(px(ICON))
                .child(glyph)
                .ml(px(if selected { 2. } else { 0. }))
                .mt(px(if selected { 2. } else { 0. })),
        );
    if enabled {
        target = target
            .focus_visible(focus::ring_inset(theme))
            // Holding one looks no different from pointing at it.
            .hover(move |style| {
                let style = style.border_color(rgb(theme.switch_over_border));
                if selected {
                    style.bg(rgb(theme.switch_over_fill))
                } else {
                    style
                }
            })
            .on_click(on_click);
    } else {
        target = target
            .opacity(0.45)
            .a11y_synthetic_children(|builder| builder.parent_node().set_disabled());
    }
    target
}

/// The rule is four fifths of a line of text in whole pixels, 12 at 96 DPI and 26 at 192.
pub(crate) fn rule(theme: Theme, scale: f32) -> Div {
    div()
        .flex_none()
        .w(px(1.))
        .h(px(if scale <= 1. { 12. } else { 13. }))
        .bg(rgb(theme.status_rule))
}

#[cfg(test)]
mod tests {
    use super::summary;

    /// As File Explorer gives it to screen readers.
    #[test]
    fn a_selection_and_its_size_are_read_as_one() {
        assert_eq!(
            summary("1 item selected", Some("9 bytes")),
            "1 item selected  9 bytes"
        );
        assert_eq!(summary("2 items selected", None), "2 items selected");
    }
}
