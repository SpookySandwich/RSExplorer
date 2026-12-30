//! Win32 pointer tracking and capture. A move, a leave, and a move back
//! to the same coordinates are three separate events.

use crate::{events::current_modifiers, window::WindowsWindowState};
use gpui::{MouseButton, MouseExitEvent, Pixels, PlatformInput, Point};
use windows::Win32::{
    Foundation::{E_ACCESSDENIED, HWND, POINT},
    UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, GetKeyState, SetCapture, TRACKMOUSEEVENT, TRACKMOUSEEVENT_FLAGS,
        TrackMouseEvent, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
    },
    UI::{Controls::HOVER_DEFAULT, WindowsAndMessaging::GetCursorPos},
};

/// A thread on a non-input desktop cannot track the physical pointer.
/// Asking Windows to do so posts an immediate, spurious leave after each
/// delivered move. Such a client must receive its entry and exit from the
/// same source. Always track normally when the cursor is accessible.
pub(crate) fn track(handle: HWND, flags: TRACKMOUSEEVENT_FLAGS) -> windows::core::Result<()> {
    if unsafe { GetCursorPos(&mut POINT::default()) }.is_err_and(|e| e.code() == E_ACCESSDENIED) {
        return Ok(());
    }
    unsafe {
        TrackMouseEvent(&mut TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: flags,
            hwndTrack: handle,
            dwHoverTime: HOVER_DEFAULT,
        })
    }
}

/// Read before TrackMouseEvent marks the new visit as active. The default
/// point (0, 0) is also a valid first move on a maximized window.
pub(crate) fn previous(state: &WindowsWindowState) -> Option<Point<Pixels>> {
    state.hovered.get().then(|| state.mouse_position.get())
}

pub(crate) fn repeated(
    last: Option<Point<Pixels>>,
    point: Point<Pixels>,
    button: Option<MouseButton>,
) -> bool {
    button.is_none() && last == Some(point)
}

/// A status change alone refreshes the window using the previous hit
/// test. Send the same exit used by other platforms so listeners can
/// retire hover, timers and highlights even at a flush window edge.
pub(crate) fn leave(state: &WindowsWindowState) {
    let Some(mut deliver) = state.callbacks.input.take() else {
        return;
    };
    let pressed_button = [
        (VK_LBUTTON, MouseButton::Left),
        (VK_RBUTTON, MouseButton::Right),
        (VK_MBUTTON, MouseButton::Middle),
    ]
    .into_iter()
    .find_map(|(key, button)| (unsafe { GetKeyState(key.0 as i32) } < 0).then_some(button));
    deliver(PlatformInput::MouseExited(MouseExitEvent {
        position: state.mouse_position.get(),
        modifiers: current_modifiers(),
        pressed_button,
    }));
    state.callbacks.input.set(Some(deliver));
}

// Posted button messages have no physical release to end capture. Keep
// dispatching them without redirecting the user's next mouse action.
pub(crate) fn capture_press(handle: HWND, button: MouseButton) {
    let key = match button {
        MouseButton::Left => VK_LBUTTON,
        MouseButton::Right => VK_RBUTTON,
        MouseButton::Middle => VK_MBUTTON,
        MouseButton::Navigate(_) => return,
    };
    if unsafe { GetAsyncKeyState(key.0 as i32) } < 0 {
        unsafe { SetCapture(handle) };
    }
}

#[cfg(test)]
mod tests {
    use super::repeated;
    use gpui::{MouseButton, point, px};

    #[test]
    fn suppress_only_repeated_moves_on_the_same_visit() {
        let p = point(px(0.), px(0.));
        assert!(!repeated(None, p, None));
        assert!(repeated(Some(p), p, None));
        assert!(!repeated(Some(p), p, Some(MouseButton::Left)));
        assert!(!repeated(Some(p), point(px(0.), px(1.)), None));
    }
}
