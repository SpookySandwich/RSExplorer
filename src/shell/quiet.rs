//! Before Windows starts on files it prepares a window for the progress, and that can take two
//! seconds, though the window is not shown for something that is done by then. Explorer makes a
//! folder or deletes a file at once. So Windows is told to leave the window out when the work is
//! small. Without it Windows asks in older dialogs about what stands in the way, so that is
//! looked for first, and then the window stays.
use super::{Transfer, content};
use std::{
    fs::{self, OpenOptions},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use windows::Win32::{
    Storage::FileSystem::{
        DELETE, FILE_ADD_FILE, FILE_ADD_SUBDIRECTORY, FILE_ATTRIBUTE_READONLY,
        FILE_ATTRIBUTE_SYSTEM, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    },
    UI::Shell::{FILEOPERATION_FLAGS, FOF_SILENT},
};

/// The most items, and the most data to be copied, that are certain to take no time.
const ITEMS: usize = 100;
const BYTES: u64 = 16 << 20;

pub(super) fn when(small: bool) -> FILEOPERATION_FLAGS {
    if small {
        FOF_SILENT
    } else {
        FILEOPERATION_FLAGS::default()
    }
}

fn opens(path: &Path, access: u32) -> bool {
    OpenOptions::new()
        .access_mode(access)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path)
        .is_ok()
}

struct Room {
    items: usize,
    bytes: u64,
    /// What has to be allowed on everything.
    access: u32,
    /// Whether the data is written anew, not only the names.
    data: bool,
}

impl Room {
    fn new(access: u32, data: bool) -> Self {
        Self {
            items: ITEMS,
            bytes: BYTES,
            access,
            data,
        }
    }

    fn take(&mut self, path: &Path) -> bool {
        let Ok(meta) = fs::symlink_metadata(path) else {
            return false;
        };
        let asks = FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_SYSTEM;
        if self.items == 0
            || !content::readable(&meta)
            || !meta.is_dir() && meta.file_attributes() & asks.0 != 0
            || !opens(path, self.access)
        {
            return false;
        }
        self.items -= 1;
        if meta.is_dir() {
            return fs::read_dir(path).is_ok_and(|mut entries| {
                entries.all(|entry| entry.is_ok_and(|entry| self.take(&entry.path())))
            });
        }
        if self.data {
            let Some(rest) = self.bytes.checked_sub(meta.len()) else {
                return false;
            };
            self.bytes = rest;
        }
        true
    }

    fn take_all(&mut self, paths: &[PathBuf]) -> bool {
        paths
            .iter()
            .all(|path| content::fixed_drive(path) && self.take(path))
    }
}

/// Whether something new can be put into a folder without a question.
pub(super) fn adds(folder: &Path) -> bool {
    content::fixed_drive(folder) && opens(folder, (FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY).0)
}

/// Whether these can be renamed, or go to the Recycle Bin, in no time.
pub(super) fn leaves(paths: &[PathBuf]) -> bool {
    Room::new(DELETE.0, false).take_all(paths)
}

/// Whether these can be copied or moved into a folder in no time. `beside` is for copies that
/// are given names of their own.
pub(super) fn transfers(
    paths: &[PathBuf],
    folder: &Path,
    transfer: Transfer,
    beside: bool,
) -> bool {
    let same_drive = |path: &PathBuf| path.components().next() == folder.components().next();
    let mut room = match transfer {
        Transfer::Copy => Room::new(FILE_GENERIC_READ.0, true),
        Transfer::Move if paths.iter().all(same_drive) => Room::new(DELETE.0, false),
        Transfer::Move => Room::new(DELETE.0 | FILE_GENERIC_READ.0, true),
    };
    adds(folder)
        && paths.iter().all(|path| {
            path.file_name()
                .is_some_and(|name| beside || !folder.join(name).exists())
        })
        && room.take_all(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_small_work_with_nothing_in_the_way_goes_without_a_window() {
        let folder = std::env::temp_dir().join(format!("rsexplorer-quiet-{}", std::process::id()));
        let (from, to) = (folder.join("from"), folder.join("to"));
        fs::create_dir_all(&from).unwrap();
        fs::create_dir_all(&to).unwrap();
        let file = from.join("a.txt");
        fs::write(&file, "a").unwrap();
        let one = [file.clone()];
        let whole = [from.clone()];
        assert!(adds(&to));
        assert!(leaves(&one) && leaves(&whole));
        assert!(transfers(&one, &to, Transfer::Copy, false));
        assert!(transfers(&whole, &to, Transfer::Move, false));

        // Windows asks which of two to keep, but not about a copy beside the first.
        fs::write(to.join("a.txt"), "b").unwrap();
        assert!(!transfers(&one, &to, Transfer::Move, false));
        assert!(transfers(&one, &from, Transfer::Copy, true));

        // A file another program has open, itself and in a folder.
        let held = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&file)
            .unwrap();
        assert!(!leaves(&one) && !leaves(&whole));
        drop(held);

        // Large files are renamed as quickly as small ones, but not copied.
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(BYTES + 1)
            .unwrap();
        assert!(leaves(&one));
        assert!(!transfers(&one, &from, Transfer::Copy, true));
        for index in 0..ITEMS {
            fs::write(from.join(index.to_string()), "").unwrap();
        }
        assert!(!leaves(&whole));
        assert!(!leaves(&[folder.join("nothing")]));
        fs::remove_dir_all(folder).unwrap();
    }
}
