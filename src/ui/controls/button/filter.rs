//! A single-choice filter keeps its glyph and checked state when it
//! moves from a toolbar to that toolbar's overflow menu.
use super::*;
use gpui::{AnyElement, SharedString, Toggled, prelude::FluentBuilder};

const HEIGHT: f32 = 31.;
pub(crate) const STRIP_HEIGHT: f32 = 40.;
pub(crate) const INSET_Y: f32 = (STRIP_HEIGHT - HEIGHT) / 2.;
const CORNER: f32 = 13.;

pub(crate) struct Filter {
    pub label: SharedString,
    pub glyph: &'static str,
    pub checked: bool,
}

impl Filter {
    fn face(self, button: Stateful<Div>, theme: Theme, overflow: bool) -> Stateful<Div> {
        let selected = self.checked;
        let fill = if selected {
            theme.field_accent()
        } else {
            theme.card_fill()
        };
        let text = if selected {
            theme.on_accent
        } else {
            theme.text
        };
        button
            .aria_label(self.label.clone())
            .aria_toggled(if selected {
                Toggled::True
            } else {
                Toggled::False
            })
            .flex()
            .flex_none()
            .items_center()
            .gap(px(if overflow { 12. } else { 8. }))
            .h(px(HEIGHT))
            .rounded(px(CORNER))
            .text_color(rgb(text))
            .text_size(px(14.))
            .when(selected || !overflow, |button| button.bg(rgb(fill)))
            .when(overflow, |button| button.px(px(13.)).pt(px(2.)))
            .when(!overflow, |button| button.justify_center())
            .active(move |s| s.bg(rgb(theme.pressed)).text_color(rgb(theme.text)))
            .child(
                div()
                    .flex_none()
                    .size(px(16.))
                    .font_family(crate::shell::artwork::symbol_font())
                    .text_size(px(16.))
                    .line_height(px(16.))
                    // The overflow label sits half a point below the glyph.
                    .when(overflow, |glyph| glyph.mb(px(1.)))
                    .child(self.glyph),
            )
            .child(
                div()
                    .flex_none()
                    .pb(px(if overflow { 0. } else { 1.7 }))
                    .child(self.label),
            )
    }

    pub(crate) fn tab<E: Render + 'static>(
        self,
        button: Stateful<Div>,
        theme: Theme,
        cx: &Context<E>,
    ) -> AnyElement {
        let checked = self.checked;
        let key = motion::key(
            "filter-button",
            (cx.entity_id(), self.glyph, self.label.clone()),
        );
        let tab = self
            .face(button.role(Role::Button), theme, false)
            .on_hover(motion::tracker(key, cx.weak_entity()))
            .focus_visible(focus::ring_inset(theme));
        if checked {
            motion::hold(tab, key)
        } else {
            motion::fade(tab, key, motion::state(cx, key), theme.control)
        }
    }

    pub(crate) fn choice(
        self,
        button: Stateful<Div>,
        focused: bool,
        theme: Theme,
    ) -> Stateful<Div> {
        let checked = self.checked;
        self.face(
            button.role(Role::MenuItemRadio).aria_selected(checked),
            theme,
            true,
        )
        .when(!checked, |row| {
            row.hover(move |s| s.bg(rgb(theme.bar_hover)))
        })
        .when(focused, |row| row.shadow(focus::inset_bands(theme)))
    }
}

pub(crate) fn more(button: Stateful<Div>, theme: Theme) -> Stateful<Div> {
    button
        .role(Role::Button)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(STRIP_HEIGHT))
        .bg(rgb(theme.card_fill()))
        .rounded(px(4.))
        .hover(move |s| s.bg(rgb(theme.control)))
        .active(move |s| s.bg(rgb(theme.pressed)))
        .focus_visible(move |s| s.rounded(px(0.)).shadow(focus::inset_bands(theme)))
        .child(crate::icons::icon(
            crate::icons::Icon::AddressMore,
            16.,
            rgb(theme.text),
        ))
}
