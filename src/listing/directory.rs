//! Read directory records in batches on local disks. A provider without
//! FileFullDirectoryInfo support uses the ordinary ReadDir path. We only
//! use this for normal directories, never to open a file or hydrate a link.
use super::{
    Details, Entry, Previous, Record, Scan, SortSpec, Visibility, check_cancel, provider_folder,
};
use crate::shell::content;
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    fs::{self, OpenOptions},
    io,
    mem::{offset_of, size_of},
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};
use windows::Win32::{
    Foundation::{ERROR_NO_MORE_FILES, HANDLE},
    Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_FULL_DIR_INFO, FILE_LIST_DIRECTORY, FileFullDirectoryInfo,
        FileFullDirectoryRestartInfo, GetFileInformationByHandleEx,
    },
};

#[repr(align(8))]
struct Batch([u16; 16 * 1024]);

/// Validate byte offsets without creating a reference to the variable-length
/// tail of a C struct. Return the header, its name and the remaining words.
fn take(words: &[u16]) -> Option<(FILE_FULL_DIR_INFO, &[u16], &[u16])> {
    if size_of_val(words) < size_of::<FILE_FULL_DIR_INFO>() {
        return None;
    }
    // SAFETY: the entire fixed header fits in initialized memory and consists
    // exclusively of integers. Names are sliced from the original allocation.
    let header = unsafe { words.as_ptr().cast::<FILE_FULL_DIR_INFO>().read_unaligned() };
    let next = header.NextEntryOffset as usize;
    let length = header.FileNameLength as usize;
    if length == 0 || !length.is_multiple_of(2) || !next.is_multiple_of(8) {
        return None;
    }
    let start = offset_of!(FILE_FULL_DIR_INFO, FileName) / 2;
    let end = start.checked_add(length / 2)?;
    let name = words.get(start..end)?;
    if name.iter().any(|&c| matches!(c, 0 | 47 | 58 | 92)) {
        return None;
    }
    let rest = if next == 0 {
        &[][..]
    } else {
        if next / 2 < end || next >= size_of_val(words) {
            return None;
        }
        &words[next / 2..]
    };
    Some((header, name, rest))
}

/// An enumeration row borrows its name from the current directory buffer.
/// Search can discard a non-match without constructing a path or an Entry.
pub(crate) struct Row<'a> {
    parent: &'a Path,
    pub name: &'a [u16],
    pub attributes: u32,
    pub size: u64,
    pub modified: u64,
    pub created: u64,
    pub accessed: u64,
}

impl Row<'_> {
    pub(crate) fn path(&self) -> PathBuf {
        self.path_for(&OsString::from_wide(self.name))
    }

    fn path_for(&self, leaf: &OsStr) -> PathBuf {
        let mut child = PathBuf::with_capacity(self.parent.as_os_str().len() + leaf.len() + 1);
        child.push(self.parent);
        child.push(leaf);
        child
    }

    pub(crate) fn entry(&self, provider: bool) -> Entry {
        self.entry_at(self.path(), provider)
    }

    fn entry_at(&self, path: PathBuf, provider: bool) -> Entry {
        Record::from_disk(
            path,
            self.size,
            self.modified,
            self.created,
            self.accessed,
            self.attributes,
            provider,
        )
    }

    fn same_metadata(&self, entry: &Entry) -> bool {
        matches!(entry.details, Details::Disk{created,accessed,flags,..}
            if flags == self.attributes && created == self.created && accessed == self.accessed)
            && (entry.is_dir || entry.size == Some(self.size))
            && entry.modified == crate::shell::folder::time_from_ticks(self.modified)
    }

    fn reuse_or_create(&self, index: &mut HashMap<&OsStr, &Entry>, unchanged: &mut bool) -> Entry {
        let name = OsString::from_wide(self.name);
        if let Some(entry) = index.remove(name.as_os_str())
            && self.same_metadata(entry)
        {
            return entry.clone();
        }
        *unchanged = false;
        self.entry_at(self.path_for(&name), false)
    }
}

/// Index only immutable, ordinary disk rows. This short-lived index lives
/// on the listing worker. A missing file is never copied from the prior view.
fn index_rows<'a>(
    root: &Path,
    prior: &'a [Entry],
    cancel: &AtomicBool,
) -> io::Result<HashMap<&'a OsStr, &'a Entry>> {
    let mut index = HashMap::with_capacity(prior.len());
    for item in prior {
        check_cancel(cancel)?;
        if item.sync.is_none()
            && matches!(item.details, Details::Disk { .. })
            && item
                .path
                .parent()
                .is_some_and(|p| p.as_os_str() == root.as_os_str())
            && let Some(name) = item.path.file_name()
        {
            index.insert(name, item);
        }
    }
    Ok(index)
}

/// A cursor can be suspended while a descendant directory is searched.
/// A zero offset at the end of a native record requests another batch.
struct Local {
    file: fs::File,
    data: Box<Batch>,
    next: Option<usize>,
    done: bool,
}

impl Local {
    fn open(path: &Path) -> Option<Self> {
        if !content::local_drive(path) {
            return None;
        }
        let metadata = fs::symlink_metadata(path).ok()?;
        if !metadata.is_dir() || !content::readable(&metadata) {
            return None;
        }
        let file = OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY.0)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
            .open(path)
            .ok()?;
        let mut cursor = Self {
            file,
            data: Box::new(Batch([0; 16 * 1024])),
            next: None,
            done: false,
        };
        // Probe before publishing any results. Unsupported information classes
        // fall back to ReadDir without ever replaying live search results.
        cursor.fill(true).ok()?;
        Some(cursor)
    }

    /// A borrowed view into the batch already read by open(). Consumers
    /// can stop early. The main cursor never moves and no file is opened.
    fn files(&self, visibility: Visibility) -> impl Iterator<Item = &[u16]> {
        let mut words = self.next.map_or(&[][..], |offset| &self.data.0[offset..]);
        std::iter::from_fn(move || {
            loop {
                let (info, name, rest) = take(words)?;
                words = rest;
                if info.FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0
                    && visibility.shows_attributes(info.FileAttributes)
                {
                    return Some(name);
                }
            }
        })
    }

    fn fill(&mut self, restart: bool) -> io::Result<()> {
        let class = if restart {
            FileFullDirectoryRestartInfo
        } else {
            FileFullDirectoryInfo
        };
        // SAFETY: self owns the directory handle. The buffer is 8-byte aligned
        // and a row's borrow must end before another batch can be read.
        let result = unsafe {
            GetFileInformationByHandleEx(
                HANDLE(self.file.as_raw_handle()),
                class,
                self.data.0.as_mut_ptr().cast(),
                size_of::<Batch>() as u32,
            )
        };
        match result {
            Ok(()) => self.next = Some(0),
            Err(error) if error.code() == ERROR_NO_MORE_FILES.to_hresult() => self.done = true,
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    fn next<'a>(&'a mut self, parent: &'a Path) -> io::Result<Option<Row<'a>>> {
        if self.next.is_none() && !self.done {
            self.fill(false)?;
        }
        let Some(offset) = self.next else {
            return Ok(None);
        };
        let words = self.data.0.as_slice();
        let (info, name, rest) = take(&words[offset..]).ok_or(io::ErrorKind::InvalidData)?;
        self.next = (!rest.is_empty()).then_some(words.len() - rest.len());
        Ok(Some(Row {
            parent,
            name,
            attributes: info.FileAttributes,
            size: info.EndOfFile as u64,
            modified: info.LastWriteTime as u64,
            created: info.CreationTime as u64,
            accessed: info.LastAccessTime as u64,
        }))
    }
}

enum Backend {
    Local(Local),
    // Windows ReadDir holds an entire find record. A search keeps one reader
    // per ancestor, so reserve that storage only on the provider path.
    Provider(Box<fs::ReadDir>, Vec<u16>),
}

pub(crate) struct Reader {
    root: PathBuf,
    backend: Backend,
}

impl Reader {
    pub(crate) fn open(path: &Path, depth: usize) -> io::Result<Self> {
        // Limit suspended 32 KiB buffers on a very deep tree. Ordinary
        // enumeration remains available at any depth and on network shares.
        let backend = match (depth < 16).then(|| Local::open(path)).flatten() {
            Some(local) => Backend::Local(local),
            None => Backend::Provider(Box::new(fs::read_dir(path)?), Vec::new()),
        };
        Ok(Self {
            root: path.into(),
            backend,
        })
    }

    pub(crate) fn next(&mut self) -> io::Result<Option<Row<'_>>> {
        use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
        match &mut self.backend {
            Backend::Local(local) => local.next(&self.root),
            Backend::Provider(dir, buffer) => {
                let Some(entry) = dir.next().transpose()? else {
                    return Ok(None);
                };
                let meta = entry.metadata()?;
                buffer.clear();
                buffer.extend(entry.file_name().encode_wide());
                Ok(Some(Row {
                    parent: &self.root,
                    name: buffer,
                    attributes: meta.file_attributes(),
                    size: meta.file_size(),
                    modified: meta.last_write_time(),
                    created: meta.creation_time(),
                    accessed: meta.last_access_time(),
                }))
            }
        }
    }
}

pub(super) fn local_entries(
    path: &Path,
    visibility: Visibility,
    cancel: &AtomicBool,
    sort: Option<SortSpec>,
    prior: Option<&Previous>,
    observe: impl FnOnce(&mut dyn Iterator<Item = &[u16]>),
) -> Option<io::Result<Scan>> {
    let mut cursor = Local::open(path)?;
    observe(&mut cursor.files(visibility));
    let (provider, folder) = provider_folder(path);
    let prior = prior.filter(|_| !provider);
    let mut index = if let Some(prior) = prior {
        match index_rows(path, &prior.entries, cancel) {
            Ok(map) => map,
            Err(e) => return Some(Err(e)),
        }
    } else {
        HashMap::new()
    };
    let mut unchanged = prior.is_some_and(|prior| {
        index.len() == prior.entries.len() && sort.is_some_and(|spec| prior.preserves_order(spec))
    });
    let mut keys = (sort.is_some() && !unchanged).then(|| super::order::Keys::new(index.len()));
    let mut entries = Vec::with_capacity(index.len());
    loop {
        if let Err(e) = check_cancel(cancel) {
            return Some(Err(e));
        }
        let Some(row) = cursor.next(path).ok()? else {
            // Each match consumes one exact name. A full bijection and
            // equal metadata prove that the old sorted order is still valid.
            if unchanged
                && index.is_empty()
                && let Some(prior) = prior
            {
                return Some(Ok(Scan {
                    entries: prior.entries.as_ref().clone(),
                    keys: None,
                    ordered: true,
                    provider: None,
                }));
            }
            return Some(Ok(Scan {
                entries,
                keys,
                ordered: false,
                provider: folder,
            }));
        };
        if matches!(row.name, [46] | [46, 46]) || !visibility.shows_attributes(row.attributes) {
            continue;
        }
        let entry = if index.is_empty() {
            unchanged = false;
            row.entry(provider)
        } else {
            row.reuse_or_create(&mut index, &mut unchanged)
        };
        // Windows already gave us UTF-16. Avoid traversing each full
        // path again and encoding the names a second time.
        if let Some(table) = &mut keys
            && (entry.labelled() || !table.append(row.name))
        {
            keys = None;
        }
        entries.push(entry);
    }
}
