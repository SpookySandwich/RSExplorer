//! Which folder a path leads to.

use super::os_error;
use crate::proto::Place;
use std::fs::OpenOptions;
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES,
    GetFileInformationByHandle, GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
};

/// The folder that `path` leads to, through whatever links are on the way. `None` for one that isn't on a drive of
/// this PC that has a letter.
///
/// # Errors
///
/// When there is no folder at `path`, or this user can't open it.
pub(crate) fn place_of(path: &Path) -> io::Result<Option<Place>> {
    let folder = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)?;
    let handle = HANDLE(folder.as_raw_handle());
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open as long as `folder`, and `info` is a local the call fills.
    unsafe { GetFileInformationByHandle(handle, &raw mut info) }.map_err(os_error)?;
    if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0 {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    // `\\?\D:\folder`, or `\\?\UNC\server\share\folder`. Only its start matters, but the call gives all or nothing.
    let mut real = vec![0u16; 1 << 15];
    // SAFETY: the handle is open as long as `folder`, and the buffer goes as a slice.
    let len = unsafe { GetFinalPathNameByHandleW(handle, &mut real, VOLUME_NAME_DOS) };
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    let start = String::from_utf16_lossy(real.get(..7).unwrap_or_default());
    let drive = match start.strip_prefix(r"\\?\").map(|rest| rest.as_bytes()) {
        Some([letter, b':', b'\\']) if letter.is_ascii_alphabetic() => char::from(letter.to_ascii_uppercase()),
        _ => return Ok(None),
    };
    Ok(Some(Place {
        drive,
        serial: info.dwVolumeSerialNumber,
        folder: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    }))
}
