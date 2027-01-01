//! Small safe wrappers over the Win32 calls the service, the installer and the client share, in modules by
//! Windows area.

mod language;
mod pipes;
mod place;
mod security;
mod services;
mod shell;

#[cfg(feature = "service")]
mod disk;
#[cfg(feature = "service")]
mod files;
#[cfg(feature = "service")]
mod handle;
#[cfg(feature = "rehearsal")]
mod listing;
#[cfg(feature = "service")]
mod process;
#[cfg(feature = "service")]
mod registry;
#[cfg(feature = "service")]
mod volumes;

pub(crate) use language::is_known as language_is_known;
#[cfg(all(test, feature = "service"))]
pub(crate) use language::{sort_key, testing};
pub(crate) use pipes::{pipe_available, wait_for_pipe};
pub(crate) use place::place_of;
pub(crate) use security::{current_user_sid, owner_of};
pub(crate) use services::{allowed_users, installed_version, switched_off};
pub(crate) use shell::run_elevated;

#[cfg(feature = "service")]
pub(crate) use files::{file_system, fixed_drives};
#[cfg(feature = "service")]
pub(crate) use handle::Handle;
#[cfg(feature = "rehearsal")]
pub(crate) use listing::list;
#[cfg(test)]
#[cfg(feature = "service")]
pub(crate) use process::private_bytes;
#[cfg(feature = "service")]
pub(crate) use process::{give_back, high_qos, load_only_from_system};
#[cfg(feature = "service")]
pub(crate) use registry::{Key, data_dir, program_files};
#[cfg(feature = "service")]
pub(crate) use security::{SecurityDescriptor, client_sid, interactive_user_sid, is_elevated, is_sid};
#[cfg(feature = "rehearsal")]
pub(crate) use volumes::last_usn;
#[cfg(all(test, feature = "rehearsal"))]
pub(crate) use volumes::read_usn_journal_as_a_user;
#[cfg(feature = "service")]
pub(crate) use volumes::{
    can_be_unplugged, cancel_io, create_usn_journal, ntfs_file_record, ntfs_volume_data, query_usn_journal, read_at,
    read_usn_journal,
};

use std::ffi::{OsStr, c_void};
use std::io;
use std::os::windows::ffi::OsStrExt;
use windows::Win32::Foundation::{HLOCAL, LocalFree};

#[cfg(feature = "service")]
pub(crate) use disk::{AlignedBuf, SyncHandle};

/// A NUL-terminated UTF-16 copy of `text`.
pub(crate) fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(Some(0)).collect()
}

/// A windows-rs error as an `io::Error`. A Win32 code stays the OS error it is.
pub(crate) fn os_error(e: windows::core::Error) -> io::Error {
    let code = e.code().0.cast_unsigned();
    if code & 0xFFFF_0000 == 0x8007_0000 {
        io::Error::from_raw_os_error((code & 0xFFFF).cast_signed())
    } else {
        io::Error::other(e)
    }
}

/// Memory that Windows allocated with `LocalAlloc`, freed when dropped. Only this module and its children make
/// one, each from memory that a call has just returned.
struct LocalMemory(*mut c_void);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        // SAFETY: the memory is null, which is ignored, or allocated with `LocalAlloc` and only freed here.
        unsafe { LocalFree(Some(HLOCAL(self.0))) };
    }
}
