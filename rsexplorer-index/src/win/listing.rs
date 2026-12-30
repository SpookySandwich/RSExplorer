//! What is in a folder, with each file's number on its drive. Only the rehearsal reads folders: the service reads the
//! drive's file table instead.

use super::os_error;
use crate::{le, num};
use std::fs::OpenOptions;
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows::Win32::Foundation::{ERROR_NO_MORE_FILES, HANDLE};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, FileIdBothDirectoryInfo, GetFileInformationByHandleEx,
};

/// A file or folder as its folder lists it.
pub(crate) struct Entry {
    pub name: Vec<u16>,
    /// Its file reference: its record number and that record's sequence number.
    pub reference: u64,
    pub attributes: u32,
    pub size: u64,
    pub modified: i64,
}

/// Lists the folder at `path`, without `.` and `..`.
///
/// # Errors
///
/// When the folder can't be opened or listed.
pub(crate) fn list(path: &Path) -> io::Result<Vec<Entry>> {
    let folder = OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)?;
    let mut entries = Vec::new();
    // Aligned for the structures Windows writes.
    let mut buffer = vec![0u64; 8 << 10];
    loop {
        // SAFETY: the handle is open as long as `folder`, and the buffer goes with its length in bytes.
        let read = unsafe {
            GetFileInformationByHandleEx(
                HANDLE(folder.as_raw_handle()),
                FileIdBothDirectoryInfo,
                buffer.as_mut_ptr().cast(),
                num::index_u32(size_of_val(buffer.as_slice())),
            )
        };
        match read {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_NO_MORE_FILES.to_hresult() => return Ok(entries),
            Err(e) => return Err(os_error(e)),
        }
        let bytes: Vec<u8> = buffer.iter().flat_map(|word| word.to_le_bytes()).collect();
        parse(&bytes, &mut entries).ok_or(io::ErrorKind::InvalidData)?;
    }
}

/// Reads a series of `FILE_ID_BOTH_DIR_INFO`. `None` when they don't fit in `bytes`.
fn parse(bytes: &[u8], entries: &mut Vec<Entry>) -> Option<()> {
    let mut at = 0;
    loop {
        let entry = bytes.get(at..)?;
        let len = le::u32_at(entry, 60)? as usize;
        let name: Vec<u16> = entry
            .get(104..104 + len)?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit))
            .collect();
        if name != [0x2E] && name != [0x2E, 0x2E] {
            entries.push(Entry {
                name,
                reference: le::u64_at(entry, 96)?,
                attributes: le::u32_at(entry, 56)?,
                size: le::u64_at(entry, 40)?,
                modified: le::i64_at(entry, 24)?,
            });
        }
        match le::u32_at(entry, 0)? {
            0 => return Some(()),
            next => at += next as usize,
        }
    }
}
