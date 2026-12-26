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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::MetadataExt;
    #[test]
    fn suspended_reader_and_portable_reader_match_across_directory_boundaries() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let scan = |depth| {
            let mut cursor = Reader::open(&root, depth).unwrap();
            let mut rows = Vec::new();
            let mut nested = false;
            while let Some(row) = cursor.next().unwrap() {
                if matches!(row.name, [46] | [46, 46]) {
                    continue;
                }
                let item = row.entry(false);
                let path = row.path();
                assert_eq!(path, item.path);
                if item.is_dir && !nested {
                    let mut child = Reader::open(&path, depth + 1).unwrap();
                    while let Some(file) = child.next().unwrap() {
                        if !matches!(file.name, [46] | [46, 46]) {
                            assert_eq!(file.path().parent(), Some(path.as_path()));
                        }
                    }
                    nested = true;
                }
                rows.push((path, row.attributes, item.size, row.created, row.modified));
            }
            assert!(nested && cursor.next().unwrap().is_none());
            rows.sort_unstable();
            rows
        };
        assert_eq!(scan(0), scan(16));
    }

    #[test]
    fn only_exact_unchanged_rows_can_be_shared() {
        use std::sync::Arc;
        let root = Path::new(r"D:\Shelf");
        let name: Vec<u16> = "Möwe 2.txt".encode_utf16().collect();
        let mut row = Row {
            parent: root,
            name: &name,
            size: 57,
            attributes: 32,
            modified: 123456789,
            created: 1000,
            accessed: 789,
        };
        let source = [row.entry(false)];
        let index = index_rows(root, &source, &false.into()).unwrap();
        let shared = |row: &Row<'_>| {
            let mut unchanged = true;
            let reused = row.reuse_or_create(&mut index.clone(), &mut unchanged);
            assert_eq!(Arc::ptr_eq(&source[0], &reused), unchanged);
            unchanged
        };
        assert!(shared(&row));
        row.size += 1;
        assert!(!shared(&row));
        row.size -= 1;
        row.modified += 1;
        assert!(!shared(&row));
        row.modified -= 1;
        row.created += 1;
        assert!(!shared(&row));
        row.created -= 1;
        row.accessed += 1;
        assert!(!shared(&row));
        row.accessed -= 1;
        row.attributes = 16;
        assert!(!shared(&row));
        row.attributes = 32;
        assert!(shared(&row));
        let case: Vec<u16> = "möwe 2.txt".encode_utf16().collect();
        row.name = &case;
        assert!(!shared(&row));
        assert!(
            index_rows(Path::new(r"D:\shelf"), &source, &false.into())
                .unwrap()
                .is_empty()
        );
        assert!(
            index_rows(root, &[row.entry(true)], &false.into())
                .unwrap()
                .is_empty()
        );
        assert!(index_rows(root, &source, &true.into()).is_err());
    }

    #[test]
    fn prior_sort_requires_the_same_complete_directory() {
        use super::super::SortColumn;
        use std::sync::Arc;
        let path = std::env::temp_dir().join(format!("rsexplorer-rescan-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let two = path.join("item2.txt");
        let ten = path.join("item10.txt");
        let one = path.join("item1.txt");
        for p in [&ten, &two] {
            fs::write(p, b"x").unwrap();
        }
        let visible = Visibility {
            show_hidden: true,
            show_protected: true,
        };
        let cancel = AtomicBool::new(false);
        let by_name = SortSpec::default();
        let scan = |order, prior: Option<&Previous>| {
            local_entries(&path, visible, &cancel, Some(order), prior, |_| {})
                .unwrap()
                .unwrap()
        };
        if content::local_drive(&path) && content::readable(&fs::symlink_metadata(&path).unwrap()) {
            let rows = scan(by_name, None).sorted(by_name, &cancel);
            assert_eq!(rows[0].path, two);
            let base = Previous {
                entries: Arc::new(rows),
                order: Some(by_name),
            };
            let stable = scan(by_name, Some(&base));
            assert!(stable.ordered);
            assert!(Arc::ptr_eq(&stable.entries[0], &base.entries[0]));
            let desc = SortSpec {
                descending: true,
                ..by_name
            };
            let reverse = scan(desc, Some(&base));
            assert!(!reverse.ordered);
            assert_eq!(reverse.sorted(desc, &cancel)[0].path, ten);
            let field = SortSpec {
                column: SortColumn::Title,
                ..by_name
            };
            let properties = Previous {
                entries: base.entries.clone(),
                order: Some(field),
            };
            assert!(!scan(field, Some(&properties)).ordered);
            fs::rename(&ten, &one).unwrap();
            let changed = scan(by_name, Some(&base));
            assert!(!changed.ordered);
            let current = changed.sorted(by_name, &cancel);
            assert_eq!(current[0].path, one);
            assert!(Arc::ptr_eq(&current[1], &base.entries[0]));
            fs::remove_file(one).unwrap();
            let fewer = scan(by_name, Some(&base));
            assert!(!fewer.ordered);
            assert_eq!(fewer.entries.len(), 1);
        } else {
            fs::remove_file(ten).unwrap();
        }
        fs::remove_file(two).unwrap();
        fs::remove_dir(path).unwrap();
    }

    #[test]
    fn native_directory_records_match_read_dir() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let all = Visibility {
            show_hidden: true,
            show_protected: true,
        };
        if !content::local_drive(&root) || !content::readable(&fs::symlink_metadata(&root).unwrap())
        {
            return;
        }
        let Some(result) = local_entries(&root, all, &false.into(), None, None, |_| {}) else {
            return;
        };
        let items = result.unwrap().entries;
        assert_eq!(items.len(), fs::read_dir(&root).unwrap().count());
        assert!(!items.is_empty());
        for item in items {
            let m = fs::symlink_metadata(&item.path).unwrap();
            assert_eq!(item.is_dir, m.file_attributes() & 16 != 0);
            assert_eq!(item.modified, m.modified().ok());
            assert_eq!(item.size, (!item.is_dir).then_some(m.len()));
            let super::super::Details::Disk { created, flags, .. } = item.details else {
                panic!("missing attributes")
            };
            assert_eq!(created, m.creation_time());
            assert_eq!(flags, m.file_attributes());
        }
    }
    #[test]
    fn reject_truncated_misaligned_and_overlapping_records() {
        let mut words = [0u16; 48];
        let n = offset_of!(FILE_FULL_DIR_INFO, FileNameLength) / 2;
        let name = offset_of!(FILE_FULL_DIR_INFO, FileName) / 2;
        words[n] = 2;
        words[name] = b'a' as u16;
        assert_eq!(take(&words).unwrap().1, [97]);
        assert!(take(&words[..name]).is_none());
        for next in [1, 8, 68, 70, 96, 256] {
            words[0] = next;
            assert!(take(&words).is_none());
        }
        words[0] = 0;
        for len in [0, 1, 3, 512] {
            words[n] = len;
            assert!(take(&words).is_none());
        }
        words[n] = 2;
        for bad in [0, 47, 58, 92] {
            words[name] = bad;
            assert!(take(&words).is_none());
        }
    }
}
