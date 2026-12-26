//! Shared policy for incidental reads triggered by selection, search and scrolling.
//! Opening a placeholder directly can start a download. Check the directory attributes
//! before opening and the actual handle after opening, without following the final link.
use std::{
    fs::{self, File, OpenOptions},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, Prefix},
};
use windows::{
    Win32::{
        Storage::FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_FLAG_OPEN_REPARSE_POINT, GetDriveTypeW,
        },
        System::WindowsProgramming::{DRIVE_CDROM, DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE},
    },
    core::PCWSTR,
};

fn drive_type(path: &Path) -> Option<u32> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    let drive = match prefix.kind() {
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) if path.is_absolute() => drive,
        _ => return None,
    };
    let root = [u16::from(drive), u16::from(b':'), u16::from(b'\\'), 0];
    Some(unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) })
}

pub(crate) fn local_drive(path: &Path) -> bool {
    matches!(
        drive_type(path),
        Some(DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_CDROM | DRIVE_RAMDISK)
    )
}

pub(crate) fn fixed_drive(path: &Path) -> bool {
    drive_type(path) == Some(DRIVE_FIXED)
}

/// Whether a sync provider such as OneDrive looks after a folder. Only what is in such a folder
/// has a state, and asking the Shell for one takes many times longer than this.
pub(crate) fn synced(folder: &Path) -> bool {
    use windows::Win32::Storage::CloudFilters::{
        CF_SYNC_ROOT_BASIC_INFO, CF_SYNC_ROOT_INFO_BASIC, CfGetSyncRootInfoByPath,
    };
    let mut root = CF_SYNC_ROOT_BASIC_INFO::default();
    unsafe {
        CfGetSyncRootInfoByPath(
            &windows::core::HSTRING::from(folder.as_os_str()),
            CF_SYNC_ROOT_INFO_BASIC,
            (&raw mut root).cast(),
            size_of_val(&root) as u32,
            None,
        )
    }
    .is_ok()
}

pub(crate) fn placeholder(attributes: u32) -> bool {
    let recall = FILE_ATTRIBUTE_OFFLINE
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        | FILE_ATTRIBUTE_RECALL_ON_OPEN;
    attributes & recall.0 != 0
}

pub(crate) fn readable(meta: &fs::Metadata) -> bool {
    let attributes = meta.file_attributes();
    !placeholder(attributes) && attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
}

/// Previews can open a parser merely by moving the selection. Treat an
/// Internet or Restricted mark like Explorer does, including on a cache
/// hit. Never remove a mark or follow the final reparse point to read it.
pub(crate) fn preview_allowed(path: &Path) -> bool {
    use std::io::{ErrorKind, Read};
    use windows::Win32::Foundation::{ERROR_INVALID_NAME, ERROR_NOT_SUPPORTED};
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(stream)
    {
        Ok(file) => file,
        Err(e) => {
            // On filesystems without alternate streams, e.g. FAT, the
            // stream suffix itself may be unsupported.
            return e.kind() == ErrorKind::NotFound
                || e.raw_os_error().is_some_and(|code| {
                    [ERROR_INVALID_NAME.0, ERROR_NOT_SUPPORTED.0].contains(&(code as u32))
                });
        }
    };
    if !file.metadata().is_ok_and(|m| m.is_file() && readable(&m)) {
        return false;
    }
    let mut bytes = Vec::new();
    if file.take(4096).read_to_end(&mut bytes).is_err() {
        return false;
    }
    decode_text(&bytes, false).is_some_and(|value| trusted_zone(&value))
}

fn trusted_zone(value: &str) -> bool {
    let mut transfer = false;
    let mut found = false;
    for line in value.lines().map(str::trim) {
        if line.starts_with('[') {
            transfer = line.eq_ignore_ascii_case("[ZoneTransfer]");
        } else if transfer
            && let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("ZoneId")
        {
            if !matches!(value.trim().parse::<u32>(), Ok(0..=2)) {
                return false;
            }
            found = true;
        }
    }
    found
}

#[cfg(test)]
mod zones {
    #[test]
    fn require_an_explicit_trusted_zone_when_a_mark_exists() {
        for zone in 0..=4 {
            let text =
                format!("[ZoneTransfer]\r\nZoneId={zone}\r\nHostUrl=https://example.com/item");
            assert_eq!(super::trusted_zone(&text), zone < 3);
        }
        assert!(super::trusted_zone("[zonetransfer]\n ZoneID = 1 "));
        for text in [
            "",
            "ZoneId=0",
            "[Unrelated]\nZoneId=1",
            "[ZoneTransfer]\nZoneId=unknown",
            "[ZoneTransfer]\nZoneId=2\nZoneId=3",
        ] {
            assert!(!super::trusted_zone(text));
        }
    }
}

/// The preview and text search agree on UTF-8, UTF-16 BOMs and the active
/// Windows code page, and both reject binary content.
pub(crate) fn decode_text(bytes: &[u8], truncated: bool) -> Option<String> {
    let decoded = if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        let be = bytes[0] == 0xFE;
        let units = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                if be {
                    u16::from_be_bytes([pair[0], pair[1]])
                } else {
                    u16::from_le_bytes([pair[0], pair[1]])
                }
            })
            .collect::<Vec<_>>();
        String::from_utf16_lossy(&units)
    } else {
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        match std::str::from_utf8(bytes) {
            Ok(text) => text.to_owned(),
            Err(err) if truncated && err.error_len().is_none() => {
                String::from_utf8_lossy(&bytes[..err.valid_up_to()]).into_owned()
            }
            Err(_) => super::ansi_name(bytes)?.to_string_lossy().into_owned(),
        }
    };
    if decoded.contains('\0') {
        return None;
    }
    Some(decoded)
}

pub(crate) fn open(path: &Path, meta: &fs::Metadata) -> Option<File> {
    if !meta.is_file() {
        return None;
    }
    open_snapshot(
        path,
        meta.file_attributes(),
        meta.len(),
        meta.last_write_time(),
    )
}

/// Match the open handle against the enumeration record before reading.
/// Never follow a replacement link or hydrate an offline file for a search.
pub(crate) fn open_snapshot(
    path: &Path,
    attributes: u32,
    size: u64,
    modified: u64,
) -> Option<File> {
    if placeholder(attributes)
        || attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT).0 != 0
    {
        return None;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .ok()?;
    let actual = file.metadata().ok()?;
    (actual.is_file()
        && readable(&actual)
        && size == actual.len()
        && modified == actual.last_write_time())
    .then_some(file)
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    #[test]
    fn search_refuses_non_files_and_stale_enumeration_records() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let meta = fs::symlink_metadata(&path).unwrap();
        if !readable(&meta) {
            return;
        }
        let flags = meta.file_attributes();
        let size = meta.len();
        let modified = meta.last_write_time();
        assert!(open_snapshot(&path, flags, size, modified).is_some());
        assert!(open_snapshot(&path, flags, size + 1, modified).is_none());
        assert!(open_snapshot(&path, flags, size, modified + 1).is_none());
        for flag in [
            FILE_ATTRIBUTE_OFFLINE,
            FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_DIRECTORY,
            FILE_ATTRIBUTE_REPARSE_POINT,
        ] {
            assert!(open_snapshot(&path, flags | flag.0, size, modified).is_none());
        }
    }
}

pub(crate) fn video_type(extension: &std::ffi::OsStr) -> bool {
    matches!(
        extension.to_str(),
        Some(
            "mov"
                | "m4v"
                | "mp4"
                | "mkv"
                | "webm"
                | "avi"
                | "wmv"
                | "mpg"
                | "mpeg"
                | "m2ts"
                | "mts"
                | "3gp"
                | "asf"
        )
    )
}

pub(crate) fn picture_type(extension: &std::ffi::OsStr) -> bool {
    matches!(
        extension.to_str(),
        Some(
            "avif"
                | "bmp"
                | "gif"
                | "heic"
                | "heif"
                | "ico"
                | "jpe"
                | "jfif"
                | "jpeg"
                | "jpg"
                | "png"
                | "tif"
                | "tiff"
                | "webp"
                | "jxr"
        )
    )
}
