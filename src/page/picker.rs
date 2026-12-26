//! An anchored single-choice menu. Each trigger owns its anchor, menu
//! and focus scope, even on pages with more than one picker.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyElement, Bounds, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Pixels, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Window, anchored, deferred, div, px, rgb,
};

use super::items::Collection;
use crate::{button::filter::Filter, fluent::Theme, menu, motion, scrollbar};

pub(crate) struct Picker {
    name: &'static str,
    anchor: Rc<Cell<Option<Bounds<Pixels>>>>,
    cursor: Option<usize>,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

impl Picker {
    pub fn new(name: &'static str, focus: FocusHandle) -> Self {
        Self {
            name,
            anchor: Rc::new(Cell::new(None)),
            cursor: None,
            focus: focus.tab_stop(false),
            scroll: ScrollHandle::new(),
        }
    }
    pub fn is_open(&self) -> bool {
        self.cursor.is_some()
    }

    pub fn anchor(&self, trigger: impl IntoElement) -> gpui::Div {
        let bounds = self.anchor.clone();
        div()
            .flex_none()
            .on_children_prepainted(move |children, _, _| bounds.set(children.first().copied()))
            .child(trigger)
    }

    pub fn close(&mut self) {
        self.cursor = None;
    }
}

pub(crate) trait Host: Collection + Sized {
    fn picker(&self) -> &Picker;
    fn picker_mut(&mut self) -> &mut Picker;
    fn choices(&self) -> Vec<SharedString>;
    fn chosen(&self) -> Option<usize>;
    fn return_to(&self, _: &Window) -> FocusHandle;
    fn symbol(&self, index: usize) -> &'static str;
    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>);

    fn toggle_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker_mut().cursor.take().is_some() {
            self.return_to(window).focus(window, cx);
        } else {
            let chosen = self.chosen().unwrap_or(0);
            self.picker_mut().cursor = Some(chosen);
            self.picker().scroll.scroll_to_item(chosen);
            self.picker().focus.focus(window, cx);
        }
        cx.notify();
    }

    fn apply_choice(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.picker_mut().close();
        self.return_to(window).focus(window, cx);
        if index < self.choices().len() {
            self.choose(index, window, cx);
        }
        cx.notify();
    }

    fn popup(
        &self,
        width: f32,
        theme: Theme,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let picker = self.picker();
        let cursor = picker.cursor?;
        // A pointer can move the active choice without giving it a
        // keyboard outline. Both input methods keep the same cursor.
        let keyboard = window.is_window_active()
            && window.last_input_was_keyboard()
            && picker.focus.is_focused(window);
        let rect = picker.anchor.get()?;
        let chosen = self.chosen();
        let labels = self.choices();
        let len = labels.len();
        if len == 0 {
            return None;
        }
        let rows = div()
            .id("page-choices")
            .flex()
            .flex_col()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&picker.scroll)
            .gap(px(4.))
            .children(labels.into_iter().enumerate().map(|(index, label)| {
                let checked = Some(index) == chosen;
                let row = div()
                    .id(("page-choice", index))
                    .on_hover(cx.listener(move |page, hovered: &bool, _, cx| {
                        if *hovered && page.picker().cursor.is_some_and(|old| old != index) {
                            page.picker_mut().cursor = Some(index);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |page, _, window, cx| {
                        cx.stop_propagation();
                        page.apply_choice(index, window, cx);
                    }));
                Filter {
                    label,
                    glyph: self.symbol(index),
                    checked,
                }
                .choice(row, keyboard && cursor == index, theme)
            }));
        let panel = div()
            .id("page-choice-menu")
            .role(Role::Menu)
            .aria_label(picker.name)
            .occlude()
            .track_focus(&picker.focus)
            .flex()
            .flex_col()
            .relative()
            .w(px(width))
            .max_h(px(300.))
            .px(px(2.))
            .py(px(3.))
            .rounded(px(8.))
            .shadow_lg()
            .border_1()
            .border_color(menu::edge(theme))
            .bg(rgb(theme.filter_menu_fill()))
            .text_color(rgb(theme.text))
            .text_size(px(14.))
            .on_mouse_down_out(cx.listener(
                move |page, event: &gpui::MouseDownEvent, window, cx| {
                    if !rect.contains(&event.position) {
                        page.picker_mut().close();
                        if page.picker().focus.is_focused(window) {
                            page.return_to(window).focus(window, cx);
                        }
                        cx.notify();
                    }
                },
            ))
            .on_key_down(cx.listener(move |page, event: &KeyDownEvent, window, cx| {
                let index = page.picker().cursor.unwrap_or(0).min(len - 1);
                match event.keystroke.key.as_str() {
                    "escape" | "tab" => page.toggle_picker(window, cx),
                    "down" => page.picker_mut().cursor = Some((index + 1) % len),
                    "up" => page.picker_mut().cursor = Some((index + len - 1) % len),
                    "home" => page.picker_mut().cursor = Some(0),
                    "end" => page.picker_mut().cursor = Some(len - 1),
                    "enter" | "space" => page.apply_choice(index, window, cx),
                    _ => return,
                }
                if let Some(cursor) = page.picker().cursor {
                    page.picker().scroll.scroll_to_item(cursor);
                }
                cx.notify();
                cx.stop_propagation();
            }))
            .child(rows)
            .children(scrollbar::thumb(&picker.scroll));
        let panel = motion::popup(panel, "page-choice-slide".into(), false);
        let panel = crate::text_mode::grayscale_text(panel);
        Some(
            deferred(
                anchored()
                    .position(gpui::point(
                        rect.right() - px(width + 1.),
                        rect.bottom() + px(5.),
                    ))
                    .snap_to_window_with_margin(px(6.))
                    .child(crate::native_view::over(panel, 8.)),
            )
            .priority(2)
            .into_any_element(),
        )
    }
}
