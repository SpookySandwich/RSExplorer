//! A single-column flyout. Its layout, keyboard cursor and scroll position are shared by
//! breadcrumb, history and completion lists. Only the rows on screen are constructed.

use std::{
    ops::Range,
    time::{Duration, Instant},
};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Div, ElementId, InteractiveElement, ParentElement, Pixels, Role,
    ScrollStrategy, SharedString, Size, Stateful, StatefulInteractiveElement, Styled,
    UniformListScrollHandle, Window, div, px, rgb, transparent_black, uniform_list,
};

use crate::{fluent::Theme, focus, menu, scrollbar};

/// Folder and history flyouts use menu rows. The compact path's
/// ellipsis opens a list of parent buttons. Address suggestions attach
/// directly to an editor. Keep each panel's geometry and input together.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Menu,
    Parents,
    Suggestions,
}

impl Kind {
    pub(super) const fn height(self) -> f32 {
        match self {
            Self::Menu => 32.,
            Self::Parents => 41.,
            Self::Suggestions => 40.,
        }
    }

    fn inset(self) -> f32 {
        match self {
            Self::Menu => 0.,
            Self::Parents => 2.,
            Self::Suggestions => 3.,
        }
    }

    /// However many rows it has, and however tall its window is.
    const fn tallest(self) -> f32 {
        match self {
            Self::Menu => 318.,
            Self::Parents => crate::flyout::TALLEST,
            Self::Suggestions => 378.,
        }
    }
}

pub(super) const KEYS: &str = "RSExplorerFlyout RSExplorerNavigationMenu";
const PADDING: f32 = 2.;
const FRAME: f32 = PADDING * 2.;

#[derive(Default, Clone)]
pub(super) struct Picker {
    pub(super) active: Option<usize>,
    focus_since: Option<Instant>,
    scroll: UniformListScrollHandle,
    typed: String,
    typed_at: Option<Instant>,
}

#[derive(Clone, Copy)]
pub(super) enum Step {
    First,
    Last,
    By(isize),
    Cycle(bool),
}

impl Step {
    fn next(self, active: Option<usize>, count: usize) -> Option<usize> {
        let last = count.checked_sub(1)?;
        Some(match self {
            Self::First => 0,
            Self::Last => last,
            Self::Cycle(reverse) => {
                if reverse {
                    active.and_then(|row| row.checked_sub(1)).unwrap_or(last)
                } else {
                    active.filter(|&row| row < last).map_or(0, |row| row + 1)
                }
            }
            Self::By(delta) => match active {
                None if delta < 0 => last,
                None => 0,
                Some(at) => at.saturating_add_signed(delta).min(last),
            },
        })
    }
}

/// Compare only the characters needed by this query. In particular, a new letter
/// must not allocate a lowercase copy of every filename in a large directory.
pub(super) fn starts_with_folded(label: &str, prefix: &str) -> bool {
    if let Some(part) = label.get(..prefix.len())
        && part.is_ascii()
        && prefix.is_ascii()
    {
        return part.eq_ignore_ascii_case(prefix);
    }
    let mut letters = label.chars().flat_map(char::to_lowercase);
    prefix.chars().all(|wanted| letters.next() == Some(wanted))
}

impl Picker {
    pub(super) fn first(keyboard: bool) -> Self {
        Self {
            active: Some(0),
            focus_since: keyboard.then(Instant::now),
            ..Self::default()
        }
    }

    /// A default item for Enter may exist before keyboard focus is visible.
    pub(super) fn highlighted(&self) -> Option<usize> {
        self.active.filter(|_| self.focus_since.is_some())
    }

    /// Incremental keyboard search in menu rows. Leave the address editor in charge
    /// of text when it owns keyboard focus. Repeating an initial cycles matches.
    pub(super) fn type_to_select<T>(
        &mut self,
        key: &str,
        rows: &[T],
        label: impl Fn(&T) -> &str,
    ) -> bool {
        if key.chars().count() != 1 || rows.is_empty() {
            return false;
        }
        let recent = self
            .typed_at
            .is_some_and(|at| at.elapsed() < Duration::from_secs(1));
        let key = key.to_lowercase();
        if !recent || self.typed == key {
            self.typed.clear();
        }
        let mut start = self.active.unwrap_or(0);
        if self.typed.is_empty() && self.active.is_some() {
            start = (start + 1) % rows.len();
        }
        self.typed.push_str(&key);
        self.typed_at = Some(Instant::now());
        for index in (start..rows.len()).chain(0..start) {
            if starts_with_folded(label(&rows[index]), &self.typed) {
                self.active = Some(index);
                self.focus_since = self.typed_at;
                self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
                break;
            }
        }
        true
    }

    pub(super) fn step(&mut self, step: Step, count: usize) -> Option<usize> {
        self.typed.clear();
        let next = step.next(self.active, count)?;
        self.active = Some(next);
        self.focus_since = Some(Instant::now());
        self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        Some(next)
    }

    /// The list under an editor goes round through the text that was typed, which is no row.
    pub(super) fn round(&mut self, back: bool, count: usize) -> Option<usize> {
        let last = count.checked_sub(1)?;
        self.active = match (self.active, back) {
            (None, false) => Some(0),
            (None, true) => Some(last),
            (Some(row), true) => row.checked_sub(1),
            (Some(row), false) => (row < last).then_some(row + 1),
        };
        self.focus_since = Some(Instant::now());
        if let Some(row) = self.active {
            self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
        self.active
    }

    /// In a menu the arrows move focus, while the other navigation keys
    /// belong to the viewport. Paging past a row must not change Enter's
    /// target. Editable suggestion lists go round instead.
    pub(super) fn menu_key(&mut self, key: &str, count: usize, kind: Kind) -> bool {
        if kind == Kind::Parents {
            let step = match key {
                "tab" => Step::First,
                "shift-tab" => Step::Last,
                "up" => Step::By(-1),
                "down" => Step::By(1),
                _ => return false,
            };
            if matches!(step, Step::First | Step::Last)
                || step.next(self.active, count) != self.active
            {
                self.step(step, count);
            }
            return true;
        }
        match key {
            "up" | "down" => {
                self.step(Step::Cycle(key == "up"), count);
            }
            "home" | "end" | "pageup" | "pagedown" => {
                self.typed.clear();
                let list = self.scroll.0.borrow();
                let handle = &list.base_handle;
                let mut offset = handle.offset();
                let page = handle.bounds().size.height;
                let limit = (px(kind.height() * count as f32) - page).max(px(0.));
                offset.y = match key {
                    "home" => px(0.),
                    "end" => -limit,
                    "pageup" => (offset.y + page).min(px(0.)),
                    _ => (offset.y - page).max(-limit),
                };
                handle.set_offset(offset);
            }
            _ => return false,
        }
        true
    }

    /// The panel and its viewport always agree on height, including a partial last row.
    pub(super) fn panel(
        &self,
        spec: Panel,
        window: &Window,
        cx: &App,
        render: impl Fn(Range<usize>, &mut App) -> Vec<Stateful<Div>> + 'static,
    ) -> Stateful<Div> {
        let theme = Theme::for_window(window);
        let kind = spec.kind;
        let attached = kind == Kind::Suggestions;
        let content = kind.height() * spec.count as f32;
        let Size { width, height } = spec.size(cx);
        let scrolling = spec.scrolls();
        let reserved = spec.reserved(cx);
        // A uniform list lays out each item at its intrinsic width. Make the whole
        // row clickable, including the empty space after a short filename.
        let row_width = (width - reserved - px(2. * kind.inset())).max(px(1.));
        let list = uniform_list((spec.id, 0usize), spec.count, move |range, _, cx| {
            render(range, cx)
                .into_iter()
                .map(|row| row.w(row_width).mx(px(kind.inset())))
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.scroll)
        .w_full()
        .h(height - px(FRAME));
        let handle = self.scroll.0.borrow().base_handle.clone();
        div()
            .id(spec.id)
            .role(if attached { Role::ListBox } else { Role::Menu })
            .aria_label(spec.label)
            .occlude()
            .relative()
            .flex()
            .flex_col()
            .py(px(PADDING))
            .w(width)
            .h(height)
            .rounded(px(8.))
            .when(attached, |panel| {
                panel.rounded_t(px(0.)).when(theme.contrast(), |p| {
                    p.border_1().border_color(rgb(theme.border))
                })
            })
            .when(!attached, |panel| panel.key_context(KEYS))
            .font(crate::text_mode::control_font())
            .shadow_md()
            .bg(rgb(if attached {
                theme.address_menu_fill()
            } else {
                theme.menu_fill
            }))
            .text_size(px(14.))
            .text_color(rgb(theme.text))
            .child(list)
            .when(scrolling, |panel| {
                panel.child(scrollbar::menu(&handle, content, self.focus_since))
            })
    }
}

#[derive(Clone, Copy)]
pub(super) struct Panel {
    pub(super) id: &'static str,
    pub(super) label: &'static str,
    pub(super) width: Pixels,
    /// What it has to fit in: the screen, or its window where it cannot leave that.
    pub(super) room: Size<Pixels>,
    pub(super) kind: Kind,
    pub(super) count: usize,
}

impl Panel {
    fn content(&self) -> Pixels {
        px(self.kind.height() * self.count as f32 + FRAME)
    }

    fn height(&self) -> Pixels {
        self.content()
            .min(px(self.kind.tallest()))
            .min(self.room.height)
    }

    fn scrolls(&self) -> bool {
        self.kind != Kind::Suggestions && self.content() > self.height()
    }

    /// A persistent track needs its own column. In overlay mode even
    /// a long menu retains the full clickable row and focus outline.
    fn reserved(&self, cx: &App) -> Pixels {
        if self.scrolls() && Theme::always_show_scrollbars(cx) {
            px(scrollbar::BAND)
        } else {
            px(0.)
        }
    }

    pub(super) fn size(&self, cx: &App) -> Size<Pixels> {
        let width = if self.kind == Kind::Suggestions {
            self.width
        } else {
            (self.width + self.reserved(cx)).min(self.room.width)
        };
        gpui::size(width, self.height())
    }
}

/// The text editor retains keyboard focus while a choice is previewed.
/// Keep a 40-point hit target even in the space between the fills.
pub(super) fn suggestion(
    id: impl Into<ElementId>,
    label: SharedString,
    selected: bool,
    theme: Theme,
) -> Stateful<Div> {
    let ink = if theme.contrast() && selected {
        theme.on_accent
    } else {
        theme.text
    };
    let fill = div()
        .id("choice")
        .relative()
        .flex()
        .items_center()
        .size_full()
        .px(px(12.))
        .rounded(px(4.))
        .text_color(rgb(ink))
        .whitespace_nowrap()
        .when(selected, |row| {
            row.bg(rgb(theme.suggestion_fill())).child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(10.))
                    .w(px(3.))
                    .h(px(16.))
                    .rounded_full()
                    .bg(rgb(if theme.contrast() {
                        ink
                    } else {
                        theme.field_accent()
                    })),
            )
        })
        .child(div().min_w_0().pt(px(1.)).truncate().child(label.clone()));
    div()
        .id(id)
        .role(Role::ListItem)
        .aria_label(label)
        .aria_selected(selected)
        .flex_none()
        .h(px(Kind::Suggestions.height()))
        .py(px(2.))
        .child(if selected && theme.contrast() {
            fill
        } else {
            menu::row_states_for(fill, theme)
        })
}

pub(super) fn row(
    id: impl Into<ElementId>,
    kind: Kind,
    glyph: Option<AnyElement>,
    label: SharedString,
    active: bool,
    theme: Theme,
) -> Stateful<Div> {
    let row = div()
        .id(id)
        .role(Role::MenuItem)
        .aria_label(label.clone())
        .flex()
        .flex_none()
        .items_center()
        .h(px(kind.height()))
        .border_1()
        .border_color(transparent_black())
        .px(px(if kind == Kind::Parents { 13. } else { 14. }))
        .when(kind == Kind::Parents, |row| row.pb(px(1.)))
        .gap(px(8.))
        .rounded(px(if kind == Kind::Parents { 7. } else { 4. }))
        .whitespace_nowrap()
        .text_color(rgb(theme.text))
        .children(glyph)
        .child(div().min_w_0().truncate().child(label));
    let row = row.when(active, |row| row.shadow(focus::inset_bands(theme)));
    menu::row_states_for(row, theme)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_and_moving_distinguish_a_default_item_from_keyboard_focus() {
        assert_eq!(Picker::first(true).highlighted(), Some(0));
        let mut menu = Picker::first(false);
        assert_eq!(menu.active, Some(0));
        assert_eq!(menu.highlighted(), None);
        for (key, row) in [
            ("up", 3),
            ("down", 0),
            ("down", 1),
            ("home", 1),
            ("end", 1),
            ("pageup", 1),
            ("pagedown", 1),
        ] {
            assert!(menu.menu_key(key, 4, Kind::Menu));
            assert_eq!(menu.active, Some(row));
            assert_eq!(menu.highlighted(), Some(row));
        }
    }

    #[test]
    fn suggestions_go_round_through_the_typed_text() {
        let mut list = Picker::default();
        let steps = [false, false, true, true, true, true, false, false];
        let rows = steps.map(|back| list.round(back, 3));
        let expected = [
            Some(0),
            Some(1),
            Some(0),
            None,
            Some(2),
            Some(1),
            Some(2),
            None,
        ];
        assert_eq!(rows, expected);
        assert_eq!(list.round(false, 0), None);
    }

    #[test]
    fn parent_buttons_stop_at_each_end_and_tab_returns_to_an_edge() {
        let mut picker = Picker::first(false);
        for (key, expected) in [
            ("up", None),
            ("down", Some(1)),
            ("down", Some(2)),
            ("down", Some(2)),
            ("tab", Some(0)),
            ("shift-tab", Some(2)),
            ("up", Some(1)),
        ] {
            assert!(picker.menu_key(key, 3, Kind::Parents));
            assert_eq!(picker.highlighted(), expected);
        }
    }

    #[test]
    fn incremental_selection_wraps_and_respects_unicode_names() {
        let mut menu = Picker::first(false);
        let rows = ["Alpha", "Beta", "Blue", "Kelvin", "Åland"];
        for (key, index) in [("b", 1), ("b", 2), ("b", 1), ("l", 2)] {
            assert!(menu.type_to_select(key, &rows, |label| *label));
            assert_eq!(menu.active, Some(index));
        }
        assert!(starts_with_folded(rows[3], "kel"));
        assert!(starts_with_folded(rows[4], "ål"));
        assert!(!starts_with_folded("A", "aa"));
    }

    #[test]
    fn movement_handles_empty_short_and_virtual_lists() {
        assert_eq!(Step::By(1).next(None, 0), None);
        assert_eq!(Step::By(-1).next(None, 100_000), Some(99_999));
        assert_eq!(Step::By(1).next(None, 100_000), Some(0));
        assert_eq!(Step::By(-8).next(Some(2), 3), Some(0));
        assert_eq!(Step::By(8).next(Some(2), 3), Some(2));
        assert_eq!(Step::Last.next(Some(5), 1), Some(0));
        assert_eq!(Step::First.next(Some(12), 50), Some(0));
        assert_eq!(Step::Cycle(false).next(Some(2), 3), Some(0));
        assert_eq!(Step::Cycle(true).next(Some(0), 3), Some(2));
        assert_eq!(Step::Cycle(true).next(None, 0), None);
    }
}
