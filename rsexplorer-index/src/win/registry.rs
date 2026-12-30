//! The registry, and the values the service reads there.

use super::{os_error, wide};
use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, REG_ROUTINE_FLAGS, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_MULTI_SZ, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::core::PCWSTR;
use windows_registry::LOCAL_MACHINE;

/// An open HKLM key, closed when dropped.
pub(crate) struct Key(windows_registry::Key);

/// A registry status as a result.
///
/// # Errors
///
/// A `WIN32_ERROR` other than success, as its OS error.
fn reg(result: windows::Win32::Foundation::WIN32_ERROR) -> io::Result<()> {
    if result == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(result.0.cast_signed()))
    }
}

impl Key {
    /// Opens `HKLM\{path}` to read and write, and creates it if needed.
    ///
    /// # Errors
    ///
    /// Any error from Windows for creating or opening the key.
    pub(crate) fn create(path: &str) -> io::Result<Key> {
        let mut options = LOCAL_MACHINE.options();
        options.read().write().create();
        options.open(path).map(Key).map_err(os_error)
    }

    /// Opens `HKLM\{path}` to read, without creating it.
    ///
    /// # Errors
    ///
    /// `NotFound` when there is no such key, and any other error from Windows for opening it.
    pub(crate) fn open(path: &str) -> io::Result<Key> {
        LOCAL_MACHINE.open(path).map(Key).map_err(os_error)
    }

    /// Reads a value of one of the types in `types`.
    ///
    /// # Errors
    ///
    /// `NotFound` when the key has no such value, and any other error from reading it.
    fn get(&self, name: &str, types: REG_ROUTINE_FLAGS) -> io::Result<Vec<u16>> {
        let name = wide(name);
        let read = |buf: Option<&mut [u16]>| {
            let mut len = buf
                .as_deref()
                .map_or(0, |buf| u32::try_from(size_of_val(buf)).unwrap_or(u32::MAX));
            let buf = buf.map(|buf| buf.as_mut_ptr().cast());
            // SAFETY: the key is open as long as `self`, and `name` ends in a NUL and outlives the call. `len` is the
            // buffer's size in bytes. Without a buffer, the call only writes the value's size to `len`.
            reg(unsafe {
                RegGetValueW(
                    HKEY(self.0.as_raw()),
                    None,
                    PCWSTR(name.as_ptr()),
                    types,
                    None,
                    buf,
                    Some(&raw mut len),
                )
            })
            .map(|()| len as usize)
        };
        let mut buf = vec![0u16; read(None)?.div_ceil(2)];
        let len = read(Some(&mut buf))?;
        buf.truncate(len / 2);
        Ok(buf)
    }

    /// A `REG_SZ` or `REG_EXPAND_SZ` value (expanded), up to its first NUL.
    ///
    /// # Errors
    ///
    /// `NotFound` when the key has no such value, and any other error from reading it, as `get` gives.
    fn units(&self, name: &str) -> io::Result<Vec<u16>> {
        let mut buf = self.get(name, RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ)?;
        // Windows expands a value in place, which can leave characters of the original after the NUL.
        let end = buf.iter().position(|&unit| unit == 0).unwrap_or(buf.len());
        buf.truncate(end);
        Ok(buf)
    }

    /// A `REG_SZ` or `REG_EXPAND_SZ` value (expanded) that is a path, with every unit of its names.
    ///
    /// # Errors
    ///
    /// As `units`.
    pub(crate) fn path(&self, name: &str) -> io::Result<PathBuf> {
        self.units(name).map(|units| PathBuf::from(OsString::from_wide(&units)))
    }

    /// A `REG_MULTI_SZ` value's strings.
    ///
    /// # Errors
    ///
    /// As `units`.
    pub(crate) fn strings(&self, name: &str) -> io::Result<Vec<String>> {
        let buf = self.get(name, RRF_RT_REG_MULTI_SZ)?;
        Ok(buf
            .split(|&u| u == 0)
            .filter(|s| !s.is_empty())
            .map(String::from_utf16_lossy)
            .collect())
    }

    /// Sets a `REG_MULTI_SZ` value.
    ///
    /// # Errors
    ///
    /// Any error from writing the value.
    pub(crate) fn set_strings(&self, name: &str, values: &[String]) -> io::Result<()> {
        self.0.set_multi_string(name.to_owned(), values).map_err(os_error)
    }
}

/// Where the service keeps its snapshots and log, in LocalSystem's local app data. Only SYSTEM and administrators can
/// open it, because the snapshots list every file name on the drives.
///
/// # Errors
///
/// When LocalSystem's profile list can't be read.
pub(crate) fn data_dir() -> io::Result<PathBuf> {
    let profiles = Key::open(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\S-1-5-18")?;
    Ok(profiles
        .path("ProfileImagePath")?
        .join("AppData")
        .join("Local")
        .join(crate::names::FOLDER))
}

/// Program Files, where only administrators can change what is there.
///
/// # Errors
///
/// When Windows doesn't say where that is.
pub(crate) fn program_files() -> io::Result<PathBuf> {
    Key::open(r"SOFTWARE\Microsoft\Windows\CurrentVersion")?.path("ProgramFilesDir")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_folders_only_administrators_can_change() {
        let programs = program_files().unwrap();
        assert!(programs.is_absolute() && programs.is_dir());
        let data = data_dir().unwrap();
        assert!(data.is_absolute() && data.ends_with(crate::names::FOLDER));
        // LocalSystem's profile, not the one this test runs in.
        assert!(!data.starts_with(std::env::var_os("USERPROFILE").unwrap()));
    }

    #[test]
    fn a_key_that_is_not_there_is_said_to_be_missing() {
        let missing = Key::open(r"SOFTWARE\RSExplorer index test, never made");
        assert_eq!(missing.err().map(|e| e.kind()), Some(io::ErrorKind::NotFound));
    }
}
