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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_the_same_one_whatever_its_case_and_a_file_is_none() {
        let dir = std::env::temp_dir().join(format!("rsexplorer-place-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Inner")).unwrap();
        std::fs::write(dir.join("file"), "x").unwrap();
        let place = place_of(&dir.join("Inner"));
        let same = place_of(&dir.join("INNER"));
        let outer = place_of(&dir);
        let file = place_of(&dir.join("file"));
        let missing = place_of(&dir.join("missing"));
        std::fs::remove_dir_all(&dir).unwrap();
        let place = place.unwrap().unwrap();
        assert_eq!(same.unwrap(), Some(place));
        let outer = outer.unwrap().unwrap();
        assert_ne!(outer.folder, place.folder);
        assert_eq!((outer.drive, outer.serial), (place.drive, place.serial));
        assert_eq!(file.unwrap_err().kind(), io::ErrorKind::NotADirectory);
        assert_eq!(missing.unwrap_err().kind(), io::ErrorKind::NotFound);
    }
}
