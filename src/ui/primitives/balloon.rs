//! The balloon Windows hangs on an edit box to say what it will not take. It is the system's
//! own tooltip control, so it looks as it does on every other edit box of this PC.
use gpui::{Bounds, Pixels, Window};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, WPARAM},
        Graphics::Gdi::ClientToScreen,
        UI::{
            Controls::{
                TOOLTIPS_CLASSW, TTF_TRACK, TTM_ADDTOOLW, TTM_SETMAXTIPWIDTH, TTM_TRACKACTIVATE,
                TTM_TRACKPOSITION, TTS_ALWAYSTIP, TTS_BALLOON, TTS_NOPREFIX, TTTOOLINFOW,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_STYLE, WS_EX_NOACTIVATE,
                WS_EX_TOPMOST, WS_POPUP,
            },
        },
    },
    core::{HSTRING, PWSTR},
};

/// How long Windows leaves one up.
pub(crate) const LASTS: std::time::Duration = std::time::Duration::from_secs(10);
/// Wide enough for the longest line of the text, which carries its own line breaks.
const WIDEST: f32 = 480.;

pub(crate) struct Balloon(HWND);

impl Balloon {
    /// Points at the foot of `target`, given in the window's own coordinates.
    pub(crate) fn show(text: &str, target: Bounds<Pixels>, window: &Window) -> Option<Self> {
        let owner = HWND(crate::owner_hwnd(window)? as _);
        let scale = window.scale_factor();
        let device = |length: Pixels| (f32::from(length) * scale).round() as i32;
        let mut at = POINT {
            x: device(target.center().x),
            y: device(target.bottom()),
        };
        let mut text: Vec<u16> = HSTRING::from(text).iter().copied().chain([0]).collect();
        // The control copies the text, and is owned by the window until it is dropped.
        unsafe {
            if !ClientToScreen(owner, &mut at).as_bool() {
                return None;
            }
            let tip = Self(
                CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                    TOOLTIPS_CLASSW,
                    None,
                    WS_POPUP | WINDOW_STYLE(TTS_BALLOON | TTS_NOPREFIX | TTS_ALWAYSTIP),
                    0,
                    0,
                    0,
                    0,
                    Some(owner),
                    None,
                    None,
                    None,
                )
                .ok()?,
            );
            let tool = TTTOOLINFOW {
                cbSize: size_of::<TTTOOLINFOW>() as u32,
                uFlags: TTF_TRACK,
                hwnd: owner,
                uId: 1,
                lpszText: PWSTR(text.as_mut_ptr()),
                ..Default::default()
            };
            let tool = LPARAM(std::ptr::from_ref(&tool) as isize);
            let send = |message, w, l| SendMessageW(tip.0, message, Some(WPARAM(w)), Some(l));
            if send(TTM_ADDTOOLW, 0, tool).0 == 0 {
                return None;
            }
            send(TTM_SETMAXTIPWIDTH, 0, LPARAM((WIDEST * scale) as isize));
            let place = (at.y << 16) | (at.x & 0xffff);
            send(TTM_TRACKPOSITION, 0, LPARAM(place as isize));
            send(TTM_TRACKACTIVATE, 1, tool);
            Some(tip)
        }
    }
}

impl Drop for Balloon {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}
