//! Tokens, SIDs and security descriptors.

#[cfg(feature = "service")]
use super::wide;
use super::{LocalMemory, os_error};
use crate::num;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE};
use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, GetSecurityInfo, SE_KERNEL_OBJECT};
use windows::Win32::Security::{
    GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_MAX_SID_SIZE,
    TOKEN_ACCESS_MASK, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::PWSTR;
#[cfg(feature = "service")]
use windows::{
    Win32::Security::{
        Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW, SDDL_REVISION_1,
        },
        RevertToSelf, SECURITY_ATTRIBUTES, TOKEN_ELEVATION, TokenElevation,
    },
    Win32::System::Pipes::ImpersonateNamedPipeClient,
    Win32::System::Threading::{GetCurrentThread, OpenProcess, OpenThreadToken, PROCESS_QUERY_LIMITED_INFORMATION},
    Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId},
    core::PCWSTR,
};

/// Takes over `handle`.
///
/// # Safety
///
/// The caller owns `handle`, an open kernel handle, and nothing else closes it.
unsafe fn owned(handle: HANDLE) -> OwnedHandle {
    // SAFETY: by this function's contract.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

/// Opens this process's token.
///
/// # Errors
///
/// Any error from opening the token, such as `access` that the process doesn't have.
fn process_token(access: TOKEN_ACCESS_MASK) -> io::Result<OwnedHandle> {
    let mut token = HANDLE::default();
    // SAFETY: the process's own pseudo-handle; `token` is a local the call writes.
    unsafe { OpenProcessToken(GetCurrentProcess(), access, &raw mut token) }.map_err(os_error)?;
    // SAFETY: `OpenProcessToken` just opened this handle, which nothing else owns or closes.
    Ok(unsafe { owned(token) })
}

#[cfg(feature = "service")]
/// Whether this process runs with an administrator's full token (after the UAC prompt).
pub(crate) fn is_elevated() -> bool {
    let Ok(token) = process_token(TOKEN_QUERY) else {
        return false;
    };
    let mut elevation = TOKEN_ELEVATION::default();
    let mut len = 0;
    // SAFETY: `token` is open; `elevation` is a local of the size passed, the structure `TokenElevation` fills, and
    // `len` a local.
    let ok = unsafe {
        GetTokenInformation(
            raw(&token),
            TokenElevation,
            Some((&raw mut elevation).cast()),
            num::size_u32::<TOKEN_ELEVATION>(),
            &raw mut len,
        )
    };
    ok.is_ok() && elevation.TokenIsElevated != 0
}

/// A SID as text ("S-1-5-…").
///
/// # Safety
/// `sid` must point to a valid SID.
///
/// # Errors
///
/// When Windows can't convert `sid`, or the text it gives isn't readable.
unsafe fn sid_string(sid: PSID) -> io::Result<String> {
    let mut text = PWSTR::null();
    // SAFETY: `sid` is valid by this function's contract, and `text` is a local the call writes.
    unsafe { ConvertSidToStringSidW(sid, &raw mut text) }.map_err(os_error)?;
    let _memory = LocalMemory(text.0.cast());
    // SAFETY: the call succeeded, so `text` ends in a NUL. `_memory` frees it after this.
    unsafe { text.to_string() }.map_err(|_| io::Error::other("unreadable SID"))
}

/// A `TOKEN_USER` followed by room for the longest SID, which its pointer refers to (winnt.h's `SE_TOKEN_USER`).
#[repr(C)]
struct TokenUserAndSid {
    user: TOKEN_USER,
    sid: [u8; SECURITY_MAX_SID_SIZE as usize],
}

/// The user this process runs as, e.g. "S-1-5-21-…-1001".
///
/// # Errors
///
/// When the process's token can't be opened or read.
pub(crate) fn current_user_sid() -> io::Result<String> {
    user_sid(&process_token(TOKEN_QUERY)?)
}

#[cfg(feature = "service")]
/// The SID of the user signed in to this PC's interactive session, read from the token of the shell
/// (the taskbar) that session runs. The helper that asks for administrator approval grants only to
/// that user, whatever account approves the prompt.
///
/// # Errors
///
/// When the shell's window or process can't be found, or its token can't be opened or read.
pub(crate) fn interactive_user_sid() -> io::Result<String> {
    let class = wide("Shell_TrayWnd");
    // SAFETY: the class name ends in a NUL and outlives the call, and no parent or child window is given.
    let window = unsafe { FindWindowExW(None, None, PCWSTR(class.as_ptr()), PCWSTR::null()) }.map_err(os_error)?;
    let mut pid = 0u32;
    // SAFETY: `window` is a window handle Windows just returned, and `pid` is a local the call writes.
    unsafe { GetWindowThreadProcessId(window, Some(&raw mut pid)) };
    // SAFETY: the call takes no pointers; a process that is gone makes it fail.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.map_err(os_error)?;
    // SAFETY: `OpenProcess` just returned this handle, which nothing else owns or closes.
    let process = unsafe { owned(process) };
    let mut token = HANDLE::default();
    // SAFETY: `process` is open, and `token` is a local the call writes.
    unsafe { OpenProcessToken(raw(&process), TOKEN_QUERY, &raw mut token) }.map_err(os_error)?;
    // SAFETY: `OpenProcessToken` just returned this handle, which nothing else owns or closes.
    let token = unsafe { owned(token) };
    user_sid(&token)
}

/// The user at the other end of a pipe that this process serves, once something was read from it. Windows says who it
/// is, so a client can't pass for another.
///
/// # Errors
///
/// When the client lets nobody see who it is, or its token can't be read.
#[cfg(feature = "service")]
pub(crate) fn client_sid(pipe: &super::Handle) -> io::Result<String> {
    // SAFETY: `pipe` is open.
    unsafe { ImpersonateNamedPipeClient(pipe.raw()) }.map_err(os_error)?;
    let mut token = HANDLE::default();
    // SAFETY: the thread's own pseudo-handle; `token` is a local the call writes.
    let opened = unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &raw mut token) };
    // SAFETY: the call takes nothing.
    if unsafe { RevertToSelf() }.is_err() {
        // This thread must not go on as somebody else.
        std::process::abort();
    }
    opened.map_err(os_error)?;
    // SAFETY: `OpenThreadToken` just opened this handle, which nothing else owns or closes.
    user_sid(&unsafe { owned(token) })
}

/// The user of the open `token`, e.g. "S-1-5-21-…-1001".
///
/// # Errors
///
/// When the token's user can't be read or written out as text.
fn user_sid(token: &OwnedHandle) -> io::Result<String> {
    let mut info = TokenUserAndSid {
        user: TOKEN_USER::default(),
        sid: [0; SECURITY_MAX_SID_SIZE as usize],
    };
    let mut len = 0;
    // SAFETY: `token` is open. `info` is a local of the size passed and starts with the `TOKEN_USER` that the call
    // fills, and `len` is a local.
    unsafe {
        GetTokenInformation(
            raw(token),
            TokenUser,
            Some((&raw mut info).cast()),
            num::size_u32::<TokenUserAndSid>(),
            &raw mut len,
        )
    }
    .map_err(os_error)?;
    // SAFETY: the call succeeded, so the pointer refers to a valid SID inside `info`, which is still alive.
    unsafe { sid_string(info.user.User.Sid) }
}

/// Whether `text` is a SID that Windows accepts, such as "S-1-5-18". Anything but "S-1-", digits and dashes is refused,
/// so `text` can't add other SDDL to a security descriptor that includes it.
#[cfg(feature = "service")]
pub(crate) fn is_sid(text: &str) -> bool {
    if !text.starts_with("S-1-") || !text.bytes().skip(4).all(|b| b.is_ascii_digit() || b == b'-') {
        return false;
    }
    let text = wide(text);
    let mut sid = PSID::default();
    // SAFETY: `text` ends in a NUL and outlives the call, and `sid` is a local the call writes.
    let converted = unsafe { ConvertStringSidToSidW(PCWSTR(text.as_ptr()), &raw mut sid) };
    let _memory = LocalMemory(sid.0);
    converted.is_ok()
}
#[cfg(feature = "service")]
/// A security descriptor built from SDDL, to create an object with.
pub(crate) struct SecurityDescriptor(LocalMemory);

// SAFETY: the descriptor is memory this value alone owns, allocated by Windows and freed once when it drops.
#[cfg(feature = "service")]
unsafe impl Send for SecurityDescriptor {}
// SAFETY: nothing changes the descriptor once it is made: the calls it is passed to only read it.
#[cfg(feature = "service")]
unsafe impl Sync for SecurityDescriptor {}

#[cfg(feature = "service")]
impl SecurityDescriptor {
    /// A security descriptor made from `sddl`, as Windows converts it.
    ///
    /// # Errors
    ///
    /// Any error from Windows for `sddl`, such as one that isn't a security descriptor.
    pub(crate) fn from_sddl(sddl: &str) -> io::Result<Self> {
        let sddl = wide(sddl);
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `sddl` ends in a NUL and outlives the call, and `sd` is a local the call writes.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &raw mut sd,
                None,
            )
        }
        .map_err(os_error)?;
        Ok(SecurityDescriptor(LocalMemory(sd.0)))
    }

    /// Valid while `self` lives.
    pub(crate) fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: num::size_u32::<SECURITY_ATTRIBUTES>(),
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: false.into(),
        }
    }
}

/// The owner of a kernel object such as a pipe, as a string SID.
///
/// # Errors
///
/// Any error from Windows for the object's security information, or when its owner can't be written out.
pub(crate) fn owner_of(object: &impl AsRawHandle) -> io::Result<String> {
    let handle = HANDLE(object.as_raw_handle());
    let mut owner = PSID::default();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the handle is open as long as the reference to its owner lives; `owner` and `sd` are locals the call
    // writes.
    let err = unsafe {
        GetSecurityInfo(
            handle,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&raw mut owner),
            None,
            None,
            None,
            Some(&raw mut sd),
        )
    };
    if err != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(err.0.cast_signed()));
    }
    let _memory = LocalMemory(sd.0);
    // SAFETY: the call succeeded, so `owner` points to the owner's SID in `sd`. `_memory` frees `sd` after this.
    unsafe { sid_string(owner) }
}

#[cfg(test)]
#[cfg(feature = "service")]
mod tests {
    use super::*;

    #[test]
    fn knows_who_it_runs_as() {
        let sid = current_user_sid().unwrap();
        assert!(sid.starts_with("S-1-5-"), "{sid}");
        assert!(is_sid(&sid));
        assert!(!is_sid("S-1-5-21)(A;;GA;;;WD"));
        assert!(!is_sid("WD"));
        assert!(!is_sid("S-1-"));
    }

    #[test]
    fn builds_security_descriptors() {
        assert!(SecurityDescriptor::from_sddl("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x12019b;;;S-1-5-11)").is_ok());
        assert!(SecurityDescriptor::from_sddl("D:P(A;;GA;;;not-a-sid)").is_err());
    }
}
