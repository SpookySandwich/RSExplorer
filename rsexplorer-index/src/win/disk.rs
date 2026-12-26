//! Reading a file or a whole volume without Windows' cache.

use super::Handle;
use std::fs::OpenOptions;
use std::io;
use std::ops::{Deref, DerefMut};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use windows::Win32::Storage::FileSystem::FILE_FLAG_OVERLAPPED;
/// A handle opened for synchronous I/O: a read or a control call on it is over when the call returns, so Windows
/// writes nothing to the caller's buffers after that. Only this module and its children make one, each from a handle
/// they opened without `FILE_FLAG_OVERLAPPED`.
#[derive(Debug)]
pub(crate) struct SyncHandle(Handle);

impl SyncHandle {
    /// Opens `path`, a file or a whole volume (`\\.\C:`), with `access` and `flags`, shared with every other program.
    /// `FILE_FLAG_OVERLAPPED` is left out of `flags`, which keeps the handle synchronous.
    ///
    /// # Errors
    ///
    /// Any error from opening `path`, such as `PermissionDenied` for a volume when the caller isn't an administrator.
    pub(crate) fn open(path: impl AsRef<Path>, access: u32, flags: u32) -> io::Result<SyncHandle> {
        OpenOptions::new()
            .access_mode(access)
            .custom_flags(flags & !FILE_FLAG_OVERLAPPED.0)
            .open(path)
            .map(|file| SyncHandle(Handle::from(file)))
    }
}

impl Deref for SyncHandle {
    type Target = Handle;
    fn deref(&self) -> &Handle {
        &self.0
    }
}

/// A zeroed buffer aligned to 4096 bytes. Unbuffered reads and the structures Windows fills need an aligned one.
pub(crate) struct AlignedBuf {
    /// 4095 bytes longer than the buffer, which starts at the first aligned byte.
    memory: Vec<u8>,
    start: usize,
    len: usize,
}

impl AlignedBuf {
    const ALIGN: usize = 4096;

    pub(crate) fn new(len: usize) -> Self {
        let memory = vec![0; len + Self::ALIGN - 1];
        let start = memory.as_ptr().align_offset(Self::ALIGN);
        AlignedBuf { memory, start, len }
    }
}

impl Deref for AlignedBuf {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.memory[self.start..self.start + self.len]
    }
}

impl DerefMut for AlignedBuf {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.memory[self.start..self.start + self.len]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffers_are_aligned_and_zeroed() {
        for len in [0, 1, 4096, 10_000, 8 << 20] {
            let mut buf = AlignedBuf::new(len);
            assert!(buf.as_ptr().addr().is_multiple_of(4096));
            assert!(buf.len() == len && buf.iter().all(|&b| b == 0));
            buf.fill(1);
            assert!(buf.iter().all(|&b| b == 1));
        }
    }
}
