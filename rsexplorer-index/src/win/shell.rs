//! Programs run elevated.

use super::{os_error, wide};
use crate::num;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SetForegroundWindow};
use windows::core::PCWSTR;
/// Runs `exe args` elevated, with the UAC prompt shown over `owner`, waits for it to finish and returns its exit
/// code.
///
/// # Errors
///
/// `ERROR_CANCELLED` when the prompt is declined, and any other error when `exe` can't be started or its exit code
/// can't be read.
pub(crate) fn run_elevated(exe: &Path, args: &str, owner: Option<isize>) -> io::Result<u32> {
    let verb = wide("runas");
    let file = wide(exe);
    let params = wide(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: num::size_u32::<SHELLEXECUTEINFOW>(),
        // The prompt still comes. Without the last flag Windows also shows a message when a policy forbids elevation,
        // and waits until someone closes it, even behind a silent setup.
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        hwnd: HWND(owner.unwrap_or(0) as *mut _),
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: `info` has its size set and points to `verb`, `file` and `params`, NUL-terminated strings that outlive
    // the call.
    let started = unsafe { ShellExecuteExW(&raw mut info) };
    if owner.is_some() {
        // The prompt took the foreground, and Windows gives it to whatever window is next.
        // SAFETY: a window that is gone by now makes the call fail.
        let _ = unsafe { SetForegroundWindow(info.hwnd) };
    }
    started.map_err(os_error)?;
    // SAFETY: `ShellExecuteExW` gave this handle to the caller to close, as `SEE_MASK_NOCLOSEPROCESS` asks, and nothing
    // else owns or closes it.
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess.0) };
    let handle = HANDLE(process.as_raw_handle());
    let mut code = 0;
    // SAFETY: `process` keeps the handle open until it drops, after this; `code` is a local the call writes.
    unsafe {
        WaitForSingleObject(handle, INFINITE);
        GetExitCodeProcess(handle, &raw mut code).map_err(os_error)?;
    }
    Ok(code)
}
