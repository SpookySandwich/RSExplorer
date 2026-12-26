//! Drives.

use super::{os_error, wide};
use std::io;
use windows::Win32::Foundation::MAX_PATH;
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW};
use windows::core::PCWSTR;

/// `DRIVE_FIXED`, which is not in the metadata with the call that returns it.
const DRIVE_FIXED: u32 = 3;

/// The letters of the fixed drives.
pub(crate) fn fixed_drives() -> impl Iterator<Item = char> {
    // SAFETY: the call takes nothing and returns a bit mask.
    let letters = unsafe { GetLogicalDrives() };
    ('A'..='Z')
        .enumerate()
        .filter(move |(i, _)| letters & (1 << i) != 0)
        .map(|(_, letter)| letter)
        .filter(|letter| {
            let root = wide(format!(r"{letter}:\"));
            // SAFETY: `root` ends in a NUL and outlives the call.
            unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_FIXED }
        })
}

/// The name of the file system ("NTFS") of the volume whose root folder is `root`.
///
/// # Errors
///
/// Any error from Windows for the volume `root`.
pub(crate) fn file_system(root: &str) -> io::Result<String> {
    let root = wide(root);
    let mut name = [0u16; MAX_PATH as usize + 1];
    // SAFETY: `root` ends in a NUL and outlives the call, and `name` is passed with its length.
    unsafe { GetVolumeInformationW(PCWSTR(root.as_ptr()), None, None, None, None, Some(&mut name)) }
        .map_err(os_error)?;
    let name = name.split(|&unit| unit == 0).next().unwrap_or_default();
    Ok(String::from_utf16_lossy(name))
}
