//! One fixed shortcut, no configurable key capture or recorded input.
//! Use a registered hotkey when available. Recent Explorer builds already
//! own Win+E, so fall back to remapping that chord.

use crate::shell::windows_error;
use std::cell::Cell;
use windows::Win32::Foundation::ERROR_CAN_NOT_COMPLETE;
use windows::{
    Win32::{
        Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, LPARAM, LRESULT, WPARAM},
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, MOD_NOREPEAT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
                VIRTUAL_KEY, VK_CONTROL, VK_E, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
            },
            WindowsAndMessaging::{
                CallNextHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, PostThreadMessageW,
                SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_HOTKEY, WM_KEYDOWN,
                WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
            },
        },
    },
    core::Result,
};

use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};
use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_FAILED, WAIT_OBJECT_0},
        System::{
            Registry::{HKEY, REG_NOTIFY_CHANGE_LAST_SET, RegNotifyChangeKeyValue},
            Threading::{CreateEventW, CreateMutexW, INFINITE},
        },
        UI::WindowsAndMessaging::{
            MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW,
            QS_ALLINPUT, WM_QUIT,
        },
    },
    core::{PCWSTR, w},
};
use winreg::{HKCU, RegKey};
static ACTIVE: AtomicBool = AtomicBool::new(false);
pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Acquire) || crate::shell::capture::stays()
}

fn event(name: PCWSTR) -> io::Result<OwnedHandle> {
    let handle = unsafe { CreateEventW(None, true, false, name) }.map_err(io::Error::other)?;
    Ok(unsafe { OwnedHandle::from_raw_handle(handle.0) })
}

pub(super) fn handle(object: &impl AsRawHandle) -> HANDLE {
    HANDLE(object.as_raw_handle())
}

pub(super) fn stop_event(settings: &RegKey) -> io::Result<OwnedHandle> {
    let stop = event(PCWSTR::null())?;
    unsafe {
        RegNotifyChangeKeyValue(
            HKEY(settings.raw_handle()),
            false,
            REG_NOTIFY_CHANGE_LAST_SET,
            Some(handle(&stop)),
            true,
        )
    }
    .ok()
    .map_err(io::Error::other)?;
    Ok(stop)
}

// Keep the Win32 message pump off the renderer and file I/O threads.
// Acknowledge installation only after Windows accepts the binding. Both
// registration and withdrawal belong to this RSExplorer process.
pub(super) fn start(exe: PathBuf, settings: RegKey) -> io::Result<()> {
    let (ready, wait) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("rsexplorer-default".into())
        .spawn(move || {
            if let Err(error) = listen(exe, settings, &ready) {
                let _ = ready.send(Err(error));
            }
        })?;
    wait.recv().unwrap_or_else(|_| {
        Err(io::Error::other(windows_error(
            ERROR_CAN_NOT_COMPLETE,
            "Windows did not confirm the default file manager",
        )))
    })
}

fn listen(
    exe: PathBuf,
    settings: RegKey,
    ready: &mpsc::SyncSender<io::Result<()>>,
) -> io::Result<()> {
    let mutex = unsafe { CreateMutexW(None, false, w!("Local\\RSExplorer.WinE.1")) }
        .map_err(io::Error::other)?;
    let duplicate = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let _mutex = unsafe { OwnedHandle::from_raw_handle(mutex.0) };
    if duplicate {
        return Err(io::Error::other(windows_error(
            ERROR_HOTKEY_ALREADY_REGISTERED,
            "RSExplorer is already handling Win+E",
        )));
    }
    let stop = stop_event(&settings)?;
    let mut message = MSG::default();
    // Establish this thread's message queue before installing the binding.
    unsafe {
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_REMOVE);
    }

    let binding = WinE::bind().map_err(io::Error::other)?;
    ACTIVE.store(true, Ordering::Release);
    crate::launch::relay::wake();
    let _ = ready.send(Ok(()));
    let result = messages(&exe, &stop, message);
    drop(binding);
    drop(_mutex);
    ACTIVE.store(false, Ordering::Release);
    crate::launch::relay::wake();
    result
}

fn messages(exe: &std::path::Path, stop: &OwnedHandle, mut message: MSG) -> io::Result<()> {
    loop {
        let result = unsafe {
            MsgWaitForMultipleObjectsEx(
                Some(&[handle(stop)]),
                INFINITE,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            )
        };
        if result == WAIT_FAILED {
            return Err(io::Error::last_os_error());
        }
        if result == WAIT_OBJECT_0 {
            return Ok(());
        }
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            if message.message == WM_QUIT {
                return Ok(());
            }
            if message.message == WM_HOTKEY && message.wParam.0 == ID as usize {
                if super::enabled(HKCU, exe).is_none() {
                    return Ok(());
                }

                // The foreground grant stays in this app. No process
                // launch or global AllowSetForegroundWindow permission.
                unlock_foreground();
                crate::launch::relay::open_start();
            }
        }
    }
}

const ID: i32 = 0x5745;
enum WinE {
    Registered,
    Remapped(HHOOK),
}

impl WinE {
    fn bind() -> Result<Self> {
        match unsafe { RegisterHotKey(None, ID, MOD_WIN | MOD_NOREPEAT, VK_E.0 as u32) } {
            Ok(()) => Ok(Self::Registered),
            Err(error) if error.code() == ERROR_HOTKEY_ALREADY_REGISTERED.to_hresult() => {
                let module = unsafe { GetModuleHandleW(None) }?;
                unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(win_e), Some(module.into()), 0) }
                    .map(Self::Remapped)
            }
            Err(error) => Err(error),
        }
    }
}

impl Drop for WinE {
    fn drop(&mut self) {
        unsafe {
            let _ = match self {
                Self::Registered => UnregisterHotKey(None, ID),
                Self::Remapped(handle) => UnhookWindowsHookEx(*handle),
            };
        }
    }
}

fn down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(key.0 as i32) < 0 }
}

/// Swallowing E leaves Windows seeing a lone Win tap, which opens Start on
/// release. A press of an unassigned key while Win is held marks the chord as
/// used, the same way any other Win+key combination does.
fn mask_win() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    };
    const MASK: VIRTUAL_KEY = VIRTUAL_KEY(0xE8); // Unassigned.
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: MASK,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let inputs = [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)];
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

/// A relative mouse move of zero: input that moves nothing.
fn unlock_foreground() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput,
    };
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: MOUSEEVENTF_MOVE,
                ..Default::default()
            },
        },
    };
    unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
}

// Only remember that this press of E was consumed, so auto-repeat cannot
// open dozens of windows. No key sequences, paths or text are retained.
thread_local! {static HANDLED:Cell<bool>=const{Cell::new(false)};}

fn consume_e(
    handled: &Cell<bool>,
    message: u32,
    chord: impl FnOnce() -> bool,
    notify: impl FnOnce() -> bool,
) -> bool {
    match message {
        WM_KEYUP | WM_SYSKEYUP => handled.replace(false),
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let consume = handled.get() || chord() && notify();
            handled.set(consume);
            consume
        }
        _ => false,
    }
}

unsafe extern "system" fn win_e(code: i32, msg: WPARAM, info: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && info.0 != 0
        && unsafe { (*(info.0 as *const KBDLLHOOKSTRUCT)).vkCode } == u32::from(VK_E.0)
        && HANDLED.with(|handled| {
            consume_e(
                handled,
                msg.0 as u32,
                || {
                    (down(VK_LWIN) || down(VK_RWIN))
                        && !down(VK_CONTROL)
                        && !down(VK_SHIFT)
                        && !down(VK_MENU)
                },
                || {
                    let posted = unsafe {
                        PostThreadMessageW(
                            GetCurrentThreadId(),
                            WM_HOTKEY,
                            WPARAM(ID as usize),
                            LPARAM(0),
                        )
                    }
                    .is_ok();
                    if posted {
                        mask_win();
                    }
                    posted
                },
            )
        })
    {
        return LRESULT(1);
    }
    unsafe { CallNextHookEx(None, code, msg, info) }
}

#[cfg(test)]
mod tests {
    use super::{Cell, WM_KEYDOWN, WM_KEYUP, consume_e};
    #[test]
    fn only_a_successful_shortcut_consumes_repeat_and_release() {
        let handled = Cell::new(false);
        assert!(!consume_e(&handled, WM_KEYDOWN, || false, || panic!()));
        assert!(!consume_e(&handled, WM_KEYUP, || false, || panic!()));
        assert!(!consume_e(&handled, WM_KEYDOWN, || true, || false));
        assert!(consume_e(&handled, WM_KEYDOWN, || true, || true));
        assert!(consume_e(&handled, WM_KEYDOWN, || panic!(), || panic!()));
        assert!(consume_e(&handled, WM_KEYUP, || panic!(), || panic!()));
        assert!(!consume_e(&handled, WM_KEYUP, || panic!(), || panic!()));
    }
}
