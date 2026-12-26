//! The keys that act on the whole window while a handler has the keyboard. The
//! handler offers the ones it has no use for, and the window decides: only its
//! own thread can be sure which other keys are held.
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::{
        Input::KeyboardAndMouse::{GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_MENU, VK_SHIFT},
        WindowsAndMessaging::{PostMessageW, WM_KEYDOWN, WM_SYSKEYDOWN},
    },
};

const TAB: u8 = 9;
const F6: u8 = 0x75;

/// Whether the window may want this message at all.
pub(super) fn worth_asking(message: u32, key: usize) -> bool {
    matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN)
        && matches!(key as u8, TAB | b'A'..=b'Z' | 0x70..=0x7B)
}

/// Whether the window acts on this key. Ask from the window's own thread.
pub(crate) fn wanted(message: u32, key: usize) -> bool {
    let held = |key: VIRTUAL_KEY| unsafe { GetKeyState(i32::from(key.0)) } < 0;
    worth_asking(message, key)
        && for_the_window(
            key as u8,
            held(VK_CONTROL),
            held(VK_SHIFT),
            message == WM_SYSKEYDOWN || held(VK_MENU),
        )
}

/// Gives the window a key as if it had been typed there.
pub(crate) fn press(window: isize, message: u32, key: usize, details: isize) {
    let window = HWND(window as _);
    let _ = unsafe { PostMessageW(Some(window), message, WPARAM(key), LPARAM(details)) };
}

/// Copying or selecting all in the preview stays with the handler.
fn for_the_window(key: u8, ctrl: bool, shift: bool, alt: bool) -> bool {
    match (ctrl, shift, alt) {
        (false, _, false) => {
            matches!(key, TAB | F6) || !shift && matches!(key, 0x72..=0x74 | 0x79 | 0x7A)
        }
        (true, false, false) => {
            matches!(key, TAB | b'E' | b'F' | b'L' | b'N' | b'R' | b'T' | b'W')
        }
        (true, true, false) => matches!(key, TAB | b'E' | b'N'),
        (false, false, true) => matches!(key, b'D' | b'P'),
        (false, true, true) => key == b'P',
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_keys_are_told_from_the_handlers_own() {
        assert!(for_the_window(TAB, false, false, false));
        assert!(for_the_window(TAB, false, true, false));
        assert!(for_the_window(b'P', false, false, true));
        assert!(for_the_window(b'W', true, false, false));
        assert!(for_the_window(0x74, false, false, false));
        for key in *b"ACVX" {
            assert!(!for_the_window(key, true, false, false));
        }
        for shift in [false, true] {
            assert!(for_the_window(TAB, true, shift, false));
            assert!(for_the_window(F6, false, shift, false));
        }
        assert!(!for_the_window(b'T', true, true, false));
        assert!(!for_the_window(b'P', false, false, false));
        assert!(!for_the_window(0x79, false, true, false));
    }

    #[test]
    fn arrows_and_released_keys_are_never_asked_about() {
        const WM_KEYUP: u32 = 0x101;
        assert!(worth_asking(WM_KEYDOWN, usize::from(b'T')));
        assert!(worth_asking(WM_SYSKEYDOWN, usize::from(b'P')));
        assert!(!worth_asking(WM_KEYUP, usize::from(b'T')));
        for arrow in 0x25..=0x28 {
            assert!(!worth_asking(WM_KEYDOWN, arrow));
        }
    }
}
