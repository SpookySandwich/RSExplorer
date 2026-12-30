//! View-only menus need no COM handlers. Track them on the window's own
//! input queue, after returning from GPUI's current input dispatch. User32
//! can then handle capture, access keys, Escape and per-monitor placement.
use super::{Answer, MenuSlot, Model, model::Popup, owner_window, screen_point};
use gpui::{Pixels, Point};
use std::cell::RefCell;
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::{
        DestroyWindow, PostMessageW, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_APP,
        WM_KEYDOWN, WM_NCDESTROY,
    },
};

const SHOW: u32 = WM_APP + 0x142;

struct Pending {
    proxy: HWND,
    at: (i32, i32),
    keyboard: bool,
    model: Model,
    send: futures_channel::oneshot::Sender<Result<Option<usize>, String>>,
    _slot: MenuSlot,
}
thread_local! {
    static NEXT:RefCell<Option<Pending>>=const{RefCell::new(None)};
}

pub(crate) fn choose(
    parent: isize,
    position: Point<Pixels>,
    scale: f32,
    keyboard: bool,
    model: Model,
) -> Result<Answer, String> {
    let slot = MenuSlot::acquire()?;
    let at = unsafe { screen_point(parent, position, scale) };
    let proxy = unsafe { owner_window(Some(HWND(parent as *mut _)), at) }?;
    let (send, receive) = futures_channel::oneshot::channel();
    NEXT.with(|cell| {
        *cell.borrow_mut() = Some(Pending {
            proxy,
            at,
            model,
            send,
            keyboard,
            _slot: slot,
        })
    });
    if let Err(e) = unsafe { PostMessageW(Some(proxy), SHOW, WPARAM(0), LPARAM(0)) } {
        unsafe {
            let _ = DestroyWindow(proxy);
        }
        return Err(e.to_string());
    }
    Ok(receive)
}

impl Pending {
    fn run(&self) -> Result<Option<usize>, String> {
        let popup = Popup::new()?;
        popup.compose(&self.model, None, false)?;
        if popup.len() == 0 {
            return Ok(None);
        }
        if self.keyboard {
            // The menu loop consumes the arrow. It only targets the
            // temporary proxy, never the parent list or another app.
            unsafe { PostMessageW(Some(self.proxy), WM_KEYDOWN, WPARAM(0x28), LPARAM(1)) }
                .map_err(|e| e.to_string())?;
        }
        let selected = unsafe {
            TrackPopupMenu(
                popup.0,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                self.at.0,
                self.at.1,
                None,
                self.proxy,
                None,
            )
        }
        .0;
        Ok(self.model.selection(None, selected as u32))
    }
}

pub(super) fn dispatch(window: HWND, message: u32) -> bool {
    if !matches!(message, SHOW | WM_NCDESTROY) {
        return false;
    }
    // No references or callback pointers are sent through window messages.
    // Drop an abandoned request when the parent closes before SHOW runs.
    let pending = NEXT.with(|cell| cell.borrow_mut().take_if(|job| job.proxy == window));
    let Some(pending) = pending else {
        return false;
    };
    if message == WM_NCDESTROY {
        return false;
    }
    let result = pending.run();
    unsafe {
        let _ = DestroyWindow(window);
    }
    let _ = pending.send.send(result);
    true
}
