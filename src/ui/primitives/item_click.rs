//! A plain press on an unselected row selects it at once. Modifiers and
//! already-selected rows wait for release, so a drag keeps the original
//! selection. A paired second press activates without selecting twice.

use std::time::Duration;

use gpui::{
    App, ClickEvent, Div, EntityId, Global, InteractiveElement, Modifiers, MouseButton,
    MouseDownEvent, div,
};

pub(crate) fn double_click_time() -> Duration {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
    Duration::from_millis(u64::from(unsafe { GetDoubleClickTime() }))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Row(pub EntityId, pub u64, pub usize);

#[derive(Default)]
struct Sequence {
    down: Option<(Row, Press)>,
    first: Option<Row>,
    caption: bool,
}
impl Global for Sequence {}

/// The label sees the down event before it bubbles to its row. Only the
/// label can arm a slow second click. Icons and secondary columns cannot.
pub fn begin_press(cx: &mut App) {
    cx.default_global::<Sequence>().caption = false;
}

pub fn caption() -> Div {
    div().on_mouse_down(MouseButton::Left, |_, _, cx| {
        cx.default_global::<Sequence>().caption = true;
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Press {
    select_now: bool,
    held_focus: bool,
    paired: bool,
}

impl Press {
    fn new(selected: bool, focused: bool, modified: bool, paired: bool) -> Self {
        Self {
            select_now: !selected && !modified && !paired,
            held_focus: selected && focused,
            paired,
        }
    }

    fn finish(self, modifiers: Modifiers, up: Modifiers, count: usize) -> Release {
        let stable = modifiers == up;
        Release {
            select: !self.select_now && !self.paired,
            activate: self.paired && count == 2 && stable,
            rename: self.held_focus && count == 1 && stable && !modifiers.modified(),
            modifiers,
        }
    }
}

pub(crate) struct Release {
    pub select: bool,
    pub activate: bool,
    pub rename: bool,
    pub modifiers: Modifiers,
}

impl Row {
    /// Returns true when the selection should be updated immediately.
    pub fn press(
        self,
        event: &MouseDownEvent,
        selected: bool,
        focused: bool,
        cx: &mut App,
    ) -> bool {
        let state = cx.default_global::<Sequence>();
        let paired = state.first.take() == Some(self) && event.click_count == 2;
        let over_label = std::mem::take(&mut state.caption);
        let press = Press::new(
            selected,
            focused && over_label,
            event.modifiers.modified(),
            paired,
        );
        state.down = Some((self, press));
        press.select_now
    }

    pub fn release(self, event: &ClickEvent, cx: &mut App) -> Option<Release> {
        if !event.standard_click() {
            return None;
        }
        let state = cx.default_global::<Sequence>();
        state.first = None;
        let down = state.down.take();
        let ClickEvent::Mouse(mouse) = event else {
            return Some(Release {
                select: true,
                activate: event.is_keyboard(),
                rename: false,
                modifiers: event.modifiers(),
            });
        };
        // A refresh or a sort between press and release invalidates the index.
        let (_, press) = down.filter(|(row, _)| *row == self)?;
        if mouse.up.click_count == 1 {
            state.first = Some(self);
        }
        Some(press.finish(
            mouse.down.modifiers,
            mouse.up.modifiers,
            mouse.up.click_count,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plain_drag_selects_the_source_but_preserves_an_existing_set() {
        let plain = Modifiers::default();
        let first = Press::new(false, true, false, false);
        assert!(first.select_now);
        let r = first.finish(plain, plain, 1);
        assert!(!r.select && !r.rename && !r.activate);
        let held = Press::new(true, true, false, false);
        assert!(!held.select_now);
        let r = held.finish(plain, plain, 1);
        assert!(r.select && r.rename && !r.activate);
        assert!(
            !Press::new(true, false, false, false)
                .finish(plain, plain, 1)
                .rename
        );
    }
    #[test]
    fn modified_click_waits_for_release_and_double_click_never_toggles_twice() {
        for key in [
            Modifiers {
                control: true,
                ..Default::default()
            },
            Modifiers {
                shift: true,
                ..Default::default()
            },
            Modifiers {
                alt: true,
                ..Default::default()
            },
        ] {
            for selected in [false, true] {
                let first = Press::new(selected, true, true, false);
                assert!(!first.select_now);
                let r = first.finish(key, key, 1);
                assert!(r.select && !r.rename && !r.activate);
                let second = Press::new(!selected, true, true, true);
                assert!(!second.select_now);
                let r = second.finish(key, key, 2);
                assert!(!r.select && !r.rename && r.activate);
                assert!(!second.finish(key, Modifiers::default(), 2).activate);
            }
        }
    }
    #[test]
    fn unmatched_second_press_cannot_open_a_different_row() {
        let plain = Modifiers::default();
        let p = Press::new(false, false, false, false);
        assert!(!p.finish(plain, plain, 2).activate);
    }
}
