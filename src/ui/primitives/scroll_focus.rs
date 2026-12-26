//! Scroll newly focused controls into view without fixing the scroll position
//! to the focused control. A wheel gesture must still be free to move away.

use crate::focus;
use gpui::{
    App, Bounds, Div, FocusHandle, InteractiveElement, ParentElement, Pixels, ScrollHandle,
    Stateful, Styled, Window, canvas, point, px,
};
use std::{cell::RefCell, collections::HashMap};

/// The scroll viewport and its nested tab stops. Keep each handle with
/// the page so changing the order or adding items preserves keyboard focus.
#[derive(Default)]
pub(crate) struct ScrollFocus {
    pub scroll: ScrollHandle,
    handles: RefCell<HashMap<&'static str, FocusHandle>>,
    previous: RefCell<Option<(Option<FocusHandle>, gpui::Size<Pixels>)>>,
}

impl ScrollFocus {
    pub(crate) fn frame<'a>(&'a self, window: &Window, cx: &'a App) -> Frame<'a> {
        let current = (window.focused(cx), window.viewport_size());
        let mut previous = self.previous.borrow_mut();
        let reveal = (previous.as_ref() != Some(&current) && window.last_input_was_keyboard())
            .then(|| current.0.clone())
            .flatten();
        let focused = current.0.clone();
        *previous = Some(current);
        Frame {
            state: self,
            reveal,
            focused,
            keyboard: window.last_input_was_keyboard(),
            cx,
        }
    }
}

pub(crate) struct Frame<'a> {
    state: &'a ScrollFocus,
    reveal: Option<FocusHandle>,
    focused: Option<FocusHandle>,
    keyboard: bool,
    cx: &'a App,
}

impl Frame<'_> {
    /// Whether the control has the keyboard.
    pub(crate) fn holds(&self, id: &'static str) -> bool {
        self.focused.is_some() && self.state.handles.borrow().get(id) == self.focused.as_ref()
    }

    /// Whether it shows that. A control the pointer went to does not.
    pub(crate) fn rings(&self, id: &'static str) -> bool {
        self.keyboard && self.holds(id)
    }

    pub(crate) fn bind(&self, id: &'static str, control: Stateful<Div>) -> Stateful<Div> {
        let mut handles = self.state.handles.borrow_mut();
        let handle = handles
            .entry(id)
            .or_insert_with(|| focus::tab_stop(self.cx));
        let control = control.track_focus(handle);
        if self.reveal.as_ref() != Some(handle) {
            return control;
        }
        let scroll = self.state.scroll.clone();
        control.relative().child(
            canvas(
                move |bounds, window, _| {
                    let delta = movement(scroll.bounds(), bounds, px(10.));
                    if delta != px(0.) {
                        let old = scroll.offset();
                        scroll.set_offset(point(old.x, old.y + delta));
                        window.request_animation_frame();
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }

    pub(crate) fn scroll(&self) -> &ScrollHandle {
        &self.state.scroll
    }
}

/// Leave space for the focus outline. Oversized controls align at the start.
fn movement(view: Bounds<Pixels>, control: Bounds<Pixels>, clearance: Pixels) -> Pixels {
    let margin = clearance.min(((view.size.height - control.size.height) * 0.5).max(px(0.)));
    let top = view.top() + margin;
    let bottom = view.bottom() - margin;
    if control.top() < top || control.size.height > view.size.height {
        top - control.top()
    } else if control.bottom() > bottom {
        bottom - control.bottom()
    } else {
        px(0.)
    }
}

/// Reveal one unscrolled child (or a row within a virtual child).
/// Only move on a focus change, so a subsequent wheel scroll remains free.
pub(crate) fn reveal(scroll: &ScrollHandle, mut rect: Bounds<Pixels>, margin: Pixels) {
    let old = scroll.offset();
    rect.origin += old;
    let delta = movement(scroll.bounds(), rect, margin);
    if delta != px(0.) {
        let y = (old.y + delta).clamp(-scroll.max_offset().y, px(0.));
        scroll.set_offset(point(old.x, y));
    }
}

pub(crate) fn bind_page_keys(page: Stateful<Div>, scroll: &ScrollHandle) -> Stateful<Div> {
    let scroll = scroll.clone();
    page.on_key_down(move |event, window, cx| {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let max = scroll.max_offset().y;
        let offset = scroll.offset();
        let page = (scroll.bounds().size.height - px(32.)).max(px(1.));
        let position = match event.keystroke.key.as_str() {
            "home" => px(0.),
            "end" => -max,
            "pageup" => offset.y + page,
            "pagedown" => offset.y - page,
            "up" => offset.y + px(32.),
            "down" => offset.y - px(32.),
            _ => return,
        };
        cx.stop_propagation();
        scroll.set_offset(point(offset.x, position.clamp(-max, px(0.))));
        window.refresh();
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    #[test]
    fn reveal_only_moves_enough_to_show_the_whole_control() {
        let rect = |y, h| Bounds::new(point(px(0.), px(y)), size(px(300.), px(h)));
        let view = rect(40., 180.);
        let needed_movement = |view, control| movement(view, control, px(10.));
        assert_eq!(needed_movement(view, rect(114., 32.)), px(0.));
        assert_eq!(needed_movement(view, rect(218., 32.)), px(-40.));
        assert_eq!(needed_movement(view, rect(14., 32.)), px(36.));
        assert_eq!(needed_movement(view, rect(42., 176.)), px(0.));
        assert_eq!(needed_movement(view, rect(0., 190.)), px(40.));
    }
}
