//! Named pipes.

use super::wide;
use std::os::windows::io::{AsRawHandle, RawHandle};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Pipes::{PeekNamedPipe, WaitNamedPipeW};
use windows::core::PCWSTR;

/// Waits up to `limit_ms` for the pipe `name` to have a free instance. It reports no result, because the caller
/// opens the pipe again either way and that reports any error.
pub(crate) fn wait_for_pipe(name: &str, limit_ms: u32) {
    let name = wide(name);
    // SAFETY: `name` ends in a NUL and outlives the call.
    let _ = unsafe { WaitNamedPipeW(PCWSTR(name.as_ptr()), limit_ms) };
}

/// How many bytes wait to be read on `pipe`, which are left there.
///
/// # Errors
///
/// Any error from `PeekNamedPipe`, which fails once the other end is closed.
pub(crate) fn pipe_available(pipe: &impl AsRawHandle) -> windows::core::Result<u32> {
    let pipe: RawHandle = pipe.as_raw_handle();
    let mut available = 0u32;
    // SAFETY: the pipe is open as long as the reference to its owner lives, no bytes are read, and `available` is a local the call
    // writes.
    unsafe { PeekNamedPipe(HANDLE(pipe), None, 0, None, Some(&raw mut available), None) }?;
    Ok(available)
}
