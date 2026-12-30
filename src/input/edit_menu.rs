//! Editing commands share their keyboard and pointer paths. A text menu keeps focus on
//! its input, including a rename in a row which commits as soon as the user clicks away.
use crate::locale::{Text, tr};
use std::{cell::Cell, rc::Rc};

use gpui::{
    Bounds, Context, CursorStyle, Deferred, MouseButton, MouseDownEvent, Pixels, Point, Role,
    Window, anchored, canvas, deferred, div, prelude::*, px, rgb, transparent_black,
};
use windows::Win32::System::{DataExchange::IsClipboardFormatAvailable, Ole::CF_UNICODETEXT};

use crate::{fluent::Theme, menu, motion, text_mode::grayscale_text};

use super::{Boundary, Edit, EditKind, Selection, TextInput};

pub(super) struct Menu {
    position: Point<Pixels>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    active: Option<usize>,
    enabled: [bool; ITEMS.len()],
}

const ITEMS: &[(EditKind, Text, &str)] = &[
    (EditKind::Undo, Text::Undo, "Ctrl+Z"),
    (EditKind::Redo, Text::Redo, "Ctrl+Y"),
    (EditKind::Cut, Text::Cut, "Ctrl+X"),
    (EditKind::Copy, Text::Copy, "Ctrl+C"),
    (EditKind::Paste, Text::Paste, "Ctrl+V"),
    (
        EditKind::Delete(Boundary::NextGrapheme),
        Text::Delete,
        "Delete",
    ),
    (EditKind::SelectAll, Text::SelectAll, "Ctrl+A"),
];

impl Menu {
    pub(super) fn contains(&self, position: Point<Pixels>) -> bool {
        self.bounds
            .get()
            .is_some_and(|rect| rect.contains(&position))
    }

    /// Pointer-opened menus start without a cursor. Arrow keys skip disabled actions.
    fn step(&mut self, reverse: bool) {
        let n = self.enabled.len();
        let mut row = self.active.unwrap_or(if reverse { 0 } else { n - 1 });
        for _ in 0..n {
            row = if reverse {
                (row + n - 1) % n
            } else {
                (row + 1) % n
            };
            if self.enabled[row] {
                self.active = Some(row);
                return;
            }
        }
    }
}

impl TextInput {
    pub(crate) fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    pub(super) fn right_click(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        let caret = self.mouse_index(event.position);
        let selected = self.selection();
        if !self.composing() && !(selected.start..=selected.end).contains(&caret) {
            self.change_selection(Selection::caret(caret), window, cx);
        }
        self.open_edit_menu(Some(event.position), window, cx);
    }

    pub(crate) fn open_edit_menu(
        &mut self,
        point_at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composing() {
            return;
        }
        window.focus(&self.focus, cx);
        self.dragging = false;
        self.history.pause();
        let selected = !self.selection().is_empty();
        let position = point_at.unwrap_or_else(|| {
            self.last_layout.as_ref().map_or_else(
                || window.mouse_position(),
                |layout| layout.caret_bounds().bottom_left(),
            )
        });
        let mut menu = Menu {
            position,
            bounds: Rc::default(),
            active: None,
            enabled: [
                self.history.can_undo(&self.text),
                self.history.can_redo(),
                selected,
                selected,
                // Query availability only. Don't fetch clipboard contents until Paste.
                unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32) }.is_ok(),
                selected,
                !self.text.content.is_empty() && self.selection().len() != self.text.content.len(),
            ],
        };
        if point_at.is_none() {
            menu.step(false);
        }
        self.menu = Some(menu);
        cx.notify();
    }

    pub(super) fn menu_key(
        &mut self,
        key: EditKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(mut menu) = self.menu.take() else {
            return false;
        };
        cx.notify();
        match key {
            EditKind::Cancel | EditKind::Menu => return true,
            EditKind::Submit => {
                if let Some(index) = menu.active {
                    self.edit(&Edit(ITEMS[index].0), window, cx);
                }
                return true;
            }
            EditKind::Move(Boundary::Start | Boundary::DocumentStart, false) => {
                menu.active = menu.enabled.iter().position(|&item| item)
            }
            EditKind::Move(Boundary::End | Boundary::DocumentEnd, false) => {
                menu.active = menu.enabled.iter().rposition(|&item| item)
            }
            EditKind::MenuStep(reverse) => menu.step(reverse),
            _ => return false,
        }
        self.menu = Some(menu);
        true
    }

    pub(super) fn edit_menu(&self, window: &Window, cx: &mut Context<Self>) -> Option<Deferred> {
        let menu = self.menu.as_ref()?;
        let theme = Theme::for_window(window);
        let bounds = menu.bounds.clone();
        let mut panel = div()
            .id("input-menu")
            .role(Role::Menu)
            .cursor(CursorStyle::Arrow)
            .occlude()
            .relative()
            .flex()
            .flex_col()
            .rounded(px(8.))
            .p(px(4.))
            .w(px(212.))
            .max_h((window.viewport_size().height - px(12.)).max(px(42.)))
            .overflow_y_scroll()
            .bg(rgb(theme.menu_fill))
            .border_1()
            .border_color(menu::edge(theme))
            .shadow_md()
            .text_size(px(14.))
            .child(
                canvas(move |rect, _, _| bounds.set(Some(rect)), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|input, _, _, cx| {
                input.menu = None;
                cx.notify();
            }));
        for (index, &(kind, text, shortcut)) in ITEMS.iter().enumerate() {
            let text = tr(text);
            if index == 2 || index == 6 {
                panel = panel.child(
                    div()
                        .flex_none()
                        .h(px(1.))
                        .my(px(3.))
                        .bg(rgb(theme.menu_rule)),
                );
            }
            let enabled = menu.enabled[index];
            let row = div()
                .id(("edit", index))
                .role(Role::MenuItem)
                .aria_label(text)
                .aria_keyshortcuts(shortcut)
                .flex()
                .items_center()
                .justify_between()
                .flex_none()
                .h(px(32.))
                .px(px(12.))
                .rounded(px(4.))
                .border_1()
                .border_color(transparent_black())
                .text_color(rgb(if enabled { theme.text } else { theme.disabled }))
                .child(text)
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(if enabled {
                            theme.secondary_text
                        } else {
                            theme.disabled
                        }))
                        .child(shortcut),
                );
            let row = if enabled {
                let row = if menu.active == Some(index) {
                    row.bg(rgb(theme.bar_hover)).border_color(rgb(theme.text))
                } else {
                    menu::row_states_for(row, theme)
                };
                row.on_click(cx.listener(move |input, _, window, cx| {
                    cx.stop_propagation();
                    input.menu = None;
                    input.edit(&Edit(kind), window, cx);
                    cx.notify();
                }))
            } else {
                row.a11y_synthetic_children(|builder| builder.parent_node().set_disabled())
            };
            panel = panel.child(row);
        }
        let panel = motion::popup(panel, "edit-menu".into(), false);
        Some(
            deferred(
                anchored()
                    .position(menu.position)
                    .snap_to_window_with_margin(px(6.))
                    .child(crate::native_view::over(grayscale_text(panel), 8.)),
            )
            .with_priority(5),
        )
    }
}
