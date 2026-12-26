//! A tab list has two Tab stops. Arrows also visit the other tabs and their
//! close buttons. Moving keyboard focus never changes the selected page.
use gpui::{App, Div, FocusHandle, InteractiveElement, Stateful, Styled, Window, div, px};

use crate::{fluent::Theme, focus};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Tab(usize),
    Close(usize),
    Add,
}

impl Part {
    pub fn index(self) -> Option<usize> {
        match self {
            Self::Tab(index) | Self::Close(index) => Some(index),
            Self::Add => None,
        }
    }

    fn step(self, key: &str, count: usize) -> Option<Self> {
        use Part::*;
        let last = count.checked_sub(1)?;
        Some(match (key, self) {
            ("left", Add) => Close(last),
            ("left", Close(i)) => Tab(i),
            ("left", Tab(0)) => Add,
            ("left", Tab(i)) => Close(i - 1),
            ("right", Add) => Tab(0),
            ("right", Tab(i)) => Close(i),
            ("right", Close(i)) if i < last => Tab(i + 1),
            ("right", Close(_)) => Add,
            ("home", Tab(_) | Close(_)) => Tab(0),
            ("end", Tab(_) | Close(_)) => Tab(last),
            _ => return None,
        })
    }
}

/// Where an item is once one of them went from one place to another.
pub(crate) fn moved(index: usize, from: usize, to: usize) -> usize {
    if index == from {
        to
    } else if from < index && index <= to {
        index - 1
    } else if to <= index && index < from {
        index + 1
    } else {
        index
    }
}

/// Pinned stops stay mounted while scrolling. One more pair of handles
/// follows the cursor so background tabs need no persistent UI state.
pub(crate) struct TabView {
    pub scope: FocusHandle,
    pub selected: FocusHandle,
    pub add: FocusHandle,
    tab: FocusHandle,
    close: FocusHandle,
    cursor: usize,
    previous: Option<Part>,
}

impl TabView {
    pub fn new(cx: &App) -> Self {
        Self {
            scope: cx.focus_handle().tab_stop(false),
            selected: focus::tab_stop(cx),
            add: focus::tab_stop(cx),
            tab: cx.focus_handle().tab_stop(false),
            close: cx.focus_handle().tab_stop(false),
            cursor: 0,
            previous: None,
        }
    }

    pub fn item(&self, item: Stateful<Div>, index: usize, selected: bool) -> Stateful<Div> {
        if selected {
            item.track_focus(&self.selected)
        } else if index == self.cursor {
            item.track_focus(&self.tab)
        } else {
            item
        }
    }

    pub fn dismiss(&self, button: Stateful<Div>, index: usize) -> Stateful<Div> {
        if index == self.cursor {
            button.track_focus(&self.close)
        } else {
            button
        }
    }

    pub fn focused(&self, selected: usize, window: &Window) -> Option<Part> {
        if self.selected.is_focused(window) {
            Some(Part::Tab(selected))
        } else if self.tab.is_focused(window) {
            Some(Part::Tab(self.cursor))
        } else if self.close.is_focused(window) {
            Some(Part::Close(self.cursor))
        } else if self.add.is_focused(window) {
            Some(Part::Add)
        } else {
            None
        }
    }

    /// Resolve the focus made by Tab, F6 or arrows before positioning
    /// the visible items. Repeated renders must not undo a wheel scroll.
    pub fn focus_change(&mut self, selected: usize, window: &Window) -> Option<Part> {
        let next = self.focused(selected, window);
        (std::mem::replace(&mut self.previous, next) != next)
            .then_some(next)
            .flatten()
    }

    /// Puts the keyboard on a tab that is not in front.
    pub fn visit(&mut self, index: usize, window: &mut Window, cx: &mut App) {
        self.cursor = index;
        window.focus(&self.tab, cx);
    }

    /// Keeps the keyboard on its tab when one is put in another place.
    pub fn moved(&mut self, from: usize, to: usize) {
        self.cursor = moved(self.cursor, from, to);
    }

    /// A selected tab merges with the strip below it. Only its sides
    /// extend beyond the slot. An inactive tab uses its own bounds.
    pub fn selection_outline(
        &self,
        left: f32,
        top: f32,
        width: f32,
        height: f32,
        theme: Theme,
        window: &Window,
    ) -> Option<Div> {
        (self.selected.is_focused(window) && window.last_input_was_keyboard()).then(|| {
            div()
                .absolute()
                .left(px(left - 1.))
                .top(px(top))
                .w(px(width + 2.))
                .h(px(height - 1.))
                .rounded_tl(px(9.))
                .rounded_tr(px(9.))
                .shadow(focus::inset_bands(theme))
        })
    }

    pub fn navigate(
        &mut self,
        key: &str,
        selected: usize,
        count: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Part> {
        let target = self.focused(selected, window)?.step(key, count)?;
        if let Some(index) = target.index() {
            self.cursor = index;
        }
        let handle = match target {
            Part::Tab(i) if i == selected => &self.selected,
            Part::Tab(_) => &self.tab,
            Part::Close(_) => &self.close,
            Part::Add => &self.add,
        };
        window.focus(handle, cx);
        Some(target)
    }
}

#[cfg(test)]
mod tests {
    use super::Part::*;

    #[test]
    fn arrow_walk_includes_close_targets_and_wraps_in_both_directions() {
        for count in 1..=64 {
            let mut target = Add;
            for i in 0..count {
                assert_eq!(target.step("right", count), Some(Tab(i)));
                assert_eq!(Tab(i).step("left", count), Some(target));
                assert_eq!(Tab(i).step("right", count), Some(Close(i)));
                assert_eq!(Close(i).step("left", count), Some(Tab(i)));
                target = Close(i);
            }
            assert_eq!(target.step("right", count), Some(Add));
            assert_eq!(Add.step("left", count), Some(target));
            assert_eq!(target.step("home", count), Some(Tab(0)));
            assert_eq!(Close(0).step("end", count), Some(Tab(count - 1)));
            assert_eq!(Add.step("end", count), None);
            assert_eq!(Tab(0).step("down", count), None);
        }
    }
}
