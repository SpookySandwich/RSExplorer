//! Reads the index at the end of a ZIP, which names every member. The Shell opens the file
//! again for each folder inside and takes seconds over what this does in milliseconds, so a
//! search through many archives cannot use it. Nothing is extracted, except the text of a
//! small member when a search asks for file contents.
//! https://pkware.cachefly.net/webdocs/casestudies/APPNOTE.TXT
use super::{Entry, Record, check_cancel};
use std::{
    collections::HashMap,
    ffi::OsStr,
    fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom},
    os::windows::ffi::OsStrExt,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
    time::SystemTime,
};

const END: u32 = 0x0605_4B50;
const END_LENGTH: usize = 22;
const LOCATOR: u32 = 0x0706_4B50;
const LOCATOR_LENGTH: usize = 20;
const LARGE_END: u32 = 0x0606_4B50;
const LARGE_END_LENGTH: usize = 56;
const HEADER: u32 = 0x0201_4B50;
const HEADER_LENGTH: usize = 46;
const LOCAL: u32 = 0x0403_4B50;
const LOCAL_LENGTH: usize = 30;

const ENCRYPTED: u16 = 1;
const UTF8: u16 = 1 << 11;

pub(crate) struct Zip {
    file: File,
    /// Bytes in front of the archive, such as the program of a self-extracting one.
    lead: u64,
    members: Vec<Member>,
}

pub(crate) struct Member {
    /// Where it is inside the archive, with backslashes.
    pub(crate) path: String,
    pub(crate) is_dir: bool,
    size: u64,
    modified: Option<SystemTime>,
    data: Data,
}

#[derive(Clone, Copy, Default)]
struct Data {
    header: u64,
    packed: u64,
    method: u16,
    flags: u16,
}

impl Member {
    pub(crate) fn has_password(&self) -> bool {
        self.data.flags & ENCRYPTED != 0
    }

    pub(crate) fn name(&self) -> &str {
        self.path
            .rsplit_once('\\')
            .map_or(&self.path, |(_, name)| name)
    }

    pub(crate) fn entry(&self, archive: &Arc<Path>) -> Entry {
        Record::member(
            archive.clone(),
            archive.join(&self.path),
            self.is_dir,
            (!self.is_dir).then_some(self.size),
            self.modified,
            Vec::new(),
        )
    }
}

impl Zip {
    /// `None` if only Windows can say what the members are called: an old archive does not
    /// tell which code page its names are in. Members marked hidden are listed like any other,
    /// as Explorer lists them.
    pub(crate) fn open(path: &Path, cancel: &AtomicBool) -> io::Result<Option<Self>> {
        let mut file = File::open(path)?;
        let index = Index::find(&mut file)?;
        file.seek(SeekFrom::Start(index.start))?;
        let mut reader = BufReader::with_capacity(1 << 16, (&file).take(index.length));
        let mut members = Members::new(path);
        let mut left = index.length;
        let mut names = Vec::new();
        let mut count = 0usize;
        while left >= HEADER_LENGTH as u64 {
            if count.is_multiple_of(1024) {
                check_cancel(cancel)?;
            }
            count += 1;
            let mut header = [0; HEADER_LENGTH];
            reader.read_exact(&mut header)?;
            if u32_at(&header, 0) != HEADER {
                return Err(damaged());
            }
            let (name, extra, comment) = (
                usize::from(u16_at(&header, 28)),
                usize::from(u16_at(&header, 30)),
                u16_at(&header, 32),
            );
            names.resize(name + extra, 0);
            reader.read_exact(&mut names)?;
            io::copy(&mut (&mut reader).take(comment.into()), &mut io::sink())?;
            left = left
                .checked_sub((HEADER_LENGTH + name + extra) as u64 + u64::from(comment))
                .ok_or_else(damaged)?;
            let (name, extra) = names.split_at(name);
            let flags = u16_at(&header, 8);
            let Some(name) = decode(name, flags) else {
                return Ok(None);
            };
            let mut size = u64::from(u32_at(&header, 24));
            let mut data = Data {
                header: u32_at(&header, 42).into(),
                packed: u32_at(&header, 20).into(),
                method: u16_at(&header, 10),
                flags,
            };
            widen(extra, [&mut size, &mut data.packed, &mut data.header]);
            members.add(
                name,
                size,
                time(u16_at(&header, 14), u16_at(&header, 12)),
                data,
            );
        }
        drop(reader);
        Ok(Some(Self {
            file,
            lead: index.lead,
            members: members.rows,
        }))
    }

    pub(crate) fn members(&self) -> &[Member] {
        &self.members
    }

    /// A member's bytes, if there are no more than `limit` and no password is needed.
    pub(crate) fn read(&self, member: &Member, limit: u64) -> Option<Vec<u8>> {
        const STORED: u16 = 0;
        const DEFLATED: u16 = 8;
        let data = member.data;
        if member.is_dir || member.size > limit || data.flags & ENCRYPTED != 0 {
            return None;
        }
        let mut file = &self.file;
        file.seek(SeekFrom::Start(self.lead.checked_add(data.header)?))
            .ok()?;
        let mut header = [0; LOCAL_LENGTH];
        file.read_exact(&mut header).ok()?;
        if u32_at(&header, 0) != LOCAL {
            return None;
        }
        let names = i64::from(u16_at(&header, 26)) + i64::from(u16_at(&header, 28));
        file.seek(SeekFrom::Current(names)).ok()?;
        let packed = file.take(data.packed);
        let mut bytes = Vec::with_capacity(member.size as usize);
        // The size in the index is a claim. Stop at the limit whatever the data expands to.
        let read = match data.method {
            STORED => packed.take(limit + 1).read_to_end(&mut bytes),
            DEFLATED => flate2::read::DeflateDecoder::new(packed)
                .take(limit + 1)
                .read_to_end(&mut bytes),
            _ => return None,
        };
        (read.is_ok() && bytes.len() as u64 <= limit).then_some(bytes)
    }
}

/// Where the list of members is in the file.
struct Index {
    start: u64,
    length: u64,
    lead: u64,
}

impl Index {
    fn find(file: &mut File) -> io::Result<Self> {
        // The end record is followed only by a comment, whose length has two bytes.
        const LONGEST: u64 = (LOCATOR_LENGTH + END_LENGTH) as u64 + u16::MAX as u64;
        let length = file.seek(SeekFrom::End(0))?;
        let from = length.saturating_sub(LONGEST);
        file.seek(SeekFrom::Start(from))?;
        let mut tail = Vec::new();
        file.take(LONGEST).read_to_end(&mut tail)?;
        let at = (0..=tail.len().checked_sub(END_LENGTH).ok_or_else(damaged)?)
            .rev()
            .find(|&at| {
                u32_at(&tail, at) == END
                    && at + END_LENGTH + usize::from(u16_at(&tail, at + 20)) <= tail.len()
            })
            .ok_or_else(damaged)?;
        let mut end = from + at as u64;
        let mut size = u64::from(u32_at(&tail, at + 12));
        let mut offset = u64::from(u32_at(&tail, at + 16));
        if let Some(locator) = at.checked_sub(LOCATOR_LENGTH)
            && u32_at(&tail, locator) == LOCATOR
        {
            let mut large = [0; LARGE_END_LENGTH];
            file.seek(SeekFrom::Start(u64_at(&tail, locator + 8)))?;
            file.read_exact(&mut large)?;
            if u32_at(&large, 0) != LARGE_END {
                return Err(damaged());
            }
            end = u64_at(&tail, locator + 8);
            size = u64_at(&large, 40);
            offset = u64_at(&large, 48);
        }
        // Offsets count from the start of the archive, which something may be put in front of.
        let start = end.checked_sub(size).ok_or_else(damaged)?;
        Ok(Self {
            start,
            length: size,
            lead: start.checked_sub(offset).ok_or_else(damaged)?,
        })
    }
}

/// An archive may list only its files. The folders they are in exist all the same.
struct Members {
    /// How long a path inside may be for the whole of it to have a name in Windows. Explorer
    /// does not list what is beyond that, and nothing could open it.
    longest: usize,
    rows: Vec<Member>,
    known: HashMap<String, usize>,
}

impl Members {
    fn new(archive: &Path) -> Self {
        const MAX_PATH: usize = 260;
        // The separator and the end of the string take one each.
        let taken = archive.as_os_str().encode_wide().count() + 2;
        Self {
            longest: MAX_PATH.saturating_sub(taken),
            rows: Vec::new(),
            known: HashMap::new(),
        }
    }

    fn fits(&self, path: &str) -> bool {
        path.encode_utf16().count() <= self.longest
    }

    fn add(&mut self, name: &str, size: u64, modified: Option<SystemTime>, data: Data) {
        let is_dir = name.ends_with('/');
        let path = name.trim_end_matches('/');
        // The rule for a member found by browsing: each part must be a plain file name, so that
        // no name in an archive can lead out of it.
        if !path
            .split('/')
            .all(|part| crate::shell::shell_name_is_literal(OsStr::new(part)))
        {
            return;
        }
        let path = path.replace('/', "\\");
        if let Some((parent, _)) = path.rsplit_once('\\') {
            self.folder(parent);
        }
        if !self.fits(&path) {
            return;
        }
        let member = Member {
            path: path.clone(),
            is_dir,
            size,
            modified,
            data,
        };
        if let Some(&row) = self.known.get(&path) {
            // A folder that its files gave away, or a newer copy of the same file.
            self.rows[row] = member;
        } else {
            self.known.insert(path, self.rows.len());
            self.rows.push(member);
        }
    }

    /// The folder at `path` and those it is in, from the outermost on. A name can go through
    /// thousands of folders, so this never calls itself, and it stops at the first one whose
    /// path is too long: so is everything below that one.
    fn folder(&mut self, path: &str) {
        let ends = path.match_indices('\\').map(|(end, _)| end);
        for end in ends.chain([path.len()]) {
            let path = &path[..end];
            if !self.fits(path) {
                return;
            }
            if self.known.contains_key(path) {
                continue;
            }
            self.known.insert(path.to_owned(), self.rows.len());
            self.rows.push(Member {
                path: path.to_owned(),
                is_dir: true,
                size: 0,
                modified: None,
                data: Data::default(),
            });
        }
    }
}

fn damaged() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn decode(name: &[u8], flags: u16) -> Option<&str> {
    if flags & UTF8 == 0 && !name.is_ascii() || name.contains(&b'\\') {
        return None;
    }
    std::str::from_utf8(name).ok()
}

/// A value too large for its 32 bits is all ones there, and in full in this extra field.
fn widen(mut extra: &[u8], values: [&mut u64; 3]) {
    const LARGE: u16 = 1;
    while extra.len() >= 4 {
        let (kind, length) = (u16_at(extra, 0), usize::from(u16_at(extra, 2)));
        let Some(mut field) = extra.get(4..4 + length) else {
            return;
        };
        if kind == LARGE {
            for value in values {
                if *value == u64::from(u32::MAX) && field.len() >= 8 {
                    *value = u64_at(field, 0);
                    field = &field[8..];
                }
            }
            return;
        }
        extra = &extra[4 + length..];
    }
}

/// A DOS date and time, which are local and count in two seconds. Windows converts one with the
/// difference from UTC there is today, not the one there was then, so Explorer shows a file from
/// the other half of the year an hour off. The same file must not have two dates here.
fn time(date: u16, time: u16) -> Option<SystemTime> {
    use windows::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        Storage::FileSystem::LocalFileTimeToFileTime,
        System::Time::SystemTimeToFileTime,
    };
    // The first moment a DOS date can hold is what an archive without dates has. Windows makes
    // it the zero of its own dates, in 1899.
    if (date, time) == (0x21, 0) {
        return crate::shell::folder::time_from_ticks(94_353_120_000_000_000);
    }
    let clock = SYSTEMTIME {
        wYear: 1980 + (date >> 9),
        wMonth: date >> 5 & 15,
        wDay: date & 31,
        wHour: time >> 11,
        wMinute: time >> 5 & 63,
        wSecond: (time & 31) * 2,
        ..Default::default()
    };
    let mut local = FILETIME::default();
    let mut ticks = FILETIME::default();
    unsafe {
        SystemTimeToFileTime(&clock, &mut local).ok()?;
        LocalFileTimeToFileTime(&local, &mut ticks).ok()?;
    }
    crate::shell::folder::time(ticks)
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from(u16_at(bytes, at)) | u32::from(u16_at(bytes, at + 2)) << 16
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from(u32_at(bytes, at)) | u64::from(u32_at(bytes, at + 4)) << 32
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::listing::{Source, Visibility};
    use std::{collections::HashSet, io::Write, path::PathBuf};

    /// A folder of its own under the temporary directory, removed afterwards.
    pub(crate) struct Scratch(pub(crate) PathBuf);
    impl Scratch {
        pub(crate) fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("rsexplorer-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) struct Item<'a> {
        pub(crate) name: &'a [u8],
        pub(crate) text: &'a [u8],
        pub(crate) flags: u16,
        pub(crate) attributes: u32,
        pub(crate) deflate: bool,
    }
    pub(crate) fn item<'a>(name: &'a str, text: &'a str) -> Item<'a> {
        Item {
            name: name.as_bytes(),
            text: text.as_bytes(),
            flags: UTF8,
            attributes: 0,
            deflate: false,
        }
    }

    /// Writes an archive a byte at a time, so that a test decides exactly what is in it.
    pub(crate) fn pack(path: &Path, lead: &[u8], items: &[Item]) {
        // 2026-07-04 13:37:42
        let stamp = [13 << 11 | 37 << 5 | 21, (2026 - 1980) << 9 | 7 << 5 | 4u16]
            .map(u16::to_le_bytes)
            .concat();
        let mut body = Vec::new();
        let mut index = Vec::new();
        for item in items {
            let mut packed = item.text.to_vec();
            if item.deflate {
                let mut encoder =
                    flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
                encoder.write_all(item.text).unwrap();
                packed = encoder.finish().unwrap();
            }
            let mut crc = flate2::Crc::new();
            crc.update(item.text);
            let at = body.len() as u32;
            let mut common = Vec::new();
            common.extend(20u16.to_le_bytes());
            common.extend(item.flags.to_le_bytes());
            common.extend(if item.deflate { 8u16 } else { 0 }.to_le_bytes());
            common.extend(&stamp);
            common.extend(crc.sum().to_le_bytes());
            common.extend((packed.len() as u32).to_le_bytes());
            common.extend((item.text.len() as u32).to_le_bytes());
            common.extend((item.name.len() as u16).to_le_bytes());
            common.extend(0u16.to_le_bytes());
            body.extend(LOCAL.to_le_bytes());
            body.extend(&common);
            body.extend(item.name);
            body.extend(packed);
            index.extend(HEADER.to_le_bytes());
            index.extend(20u16.to_le_bytes());
            index.extend(&common);
            index.extend([0; 6]);
            index.extend(item.attributes.to_le_bytes());
            index.extend(at.to_le_bytes());
            index.extend(item.name);
        }
        let mut file = lead.to_vec();
        file.extend(&body);
        file.extend(&index);
        file.extend(END.to_le_bytes());
        file.extend([0; 4]);
        file.extend([(items.len() as u16).to_le_bytes(); 2].concat());
        file.extend((index.len() as u32).to_le_bytes());
        file.extend((body.len() as u32).to_le_bytes());
        file.extend(0u16.to_le_bytes());
        std::fs::write(path, file).unwrap();
    }

    fn paths(zip: &Zip) -> Vec<&str> {
        let mut paths: Vec<_> = zip.members().iter().map(|m| m.path.as_str()).collect();
        paths.sort_unstable();
        paths
    }

    /// Path, folder, size and date of every member, as Windows' own reader has them.
    fn from_windows(archive: &Path, visibility: Visibility) -> Vec<Row> {
        let _apartment = crate::shell::Apartment::ole().unwrap();
        let source = Source::Archive(archive.into());
        let stop = AtomicBool::new(false);
        let mut folders = vec![archive.to_owned()];
        let mut rows = Vec::new();
        while let Some(folder) = folders.pop() {
            for entry in source.children(&folder, visibility, &stop).unwrap() {
                if entry.is_dir {
                    folders.push(entry.path.clone());
                }
                rows.push(row(&entry));
            }
        }
        rows.sort();
        rows
    }
    type Row = (PathBuf, bool, Option<u64>, Option<SystemTime>);
    fn row(entry: &Entry) -> Row {
        // Windows dates a folder by whatever it finds inside, so only compare files.
        let modified = entry.modified.filter(|_| !entry.is_dir);
        (entry.path.clone(), entry.is_dir, entry.size, modified)
    }
    fn from_index(archive: &Path) -> Option<Vec<Row>> {
        let stop = AtomicBool::new(false);
        let zip = Zip::open(archive, &stop).unwrap()?;
        let root = Arc::from(archive);
        let mut rows: Vec<_> = zip.members().iter().map(|m| row(&m.entry(&root))).collect();
        rows.sort();
        Some(rows)
    }

    #[test]
    fn the_index_agrees_with_windows() {
        let scratch = Scratch::new("zip-index");
        let archive = scratch.0.join("sample.zip");
        let mut hidden = item("secret/", "");
        hidden.attributes = 0x12;
        let mut quiet = item("quiet.txt", "q");
        quiet.attributes = 2;
        pack(
            &archive,
            b"",
            &[
                item("top.txt", "top"),
                item("only files/give this/away.txt", "folders"),
                item("empty/", ""),
                item("注释/チェック.txt", "names"),
                hidden,
                item("secret/inside.txt", "s"),
                quiet,
            ],
        );
        for show_hidden in [false, true] {
            let visibility = Visibility {
                show_hidden,
                show_protected: false,
            };
            let rows = from_index(&archive).unwrap();
            assert_eq!(rows.len(), 10);
            assert_eq!(rows, from_windows(&archive, visibility));
        }
    }

    #[test]
    fn a_name_cannot_lead_out_of_the_archive() {
        let scratch = Scratch::new("zip-names");
        let archive = scratch.0.join("sample.zip");
        pack(
            &archive,
            b"",
            &[
                item("../up.txt", "1"),
                item("/rooted.txt", "2"),
                item("a/../../b.txt", "3"),
                item("C:/drive.txt", "4"),
                item("file.txt:stream", "5"),
                item("NUL", "6"),
                item("dots./x.txt", "7"),
                item("fine/fine.txt", "8"),
            ],
        );
        let stop = AtomicBool::new(false);
        let zip = Zip::open(&archive, &stop).unwrap().unwrap();
        assert_eq!(paths(&zip), ["fine", r"fine\fine.txt"]);
    }

    #[test]
    fn a_member_windows_cannot_name_is_left_out() {
        let scratch = Scratch::new("zip-long");
        let archive = scratch.0.join("sample.zip");
        let room = 259 - archive.as_os_str().len() - 1;
        let (fits, long) = ("a".repeat(room), "b".repeat(room + 1));
        let deep = format!("folder/{}", "c".repeat(room));
        pack(
            &archive,
            b"",
            &[item(&fits, "1"), item(&long, "2"), item(&deep, "3")],
        );
        let visibility = Visibility {
            show_hidden: true,
            show_protected: true,
        };
        let rows = from_index(&archive).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows, from_windows(&archive, visibility));
    }

    #[test]
    fn a_name_through_thousands_of_folders_is_read_to_its_end() {
        let scratch = Scratch::new("zip-deep");
        let archive = scratch.0.join("sample.zip");
        // About the longest name that an archive can hold.
        let deep = "a/".repeat(32_000) + "b.txt";
        pack(&archive, b"", &[item(&deep, "1"), item("top.txt", "2")]);
        let stop = AtomicBool::new(false);
        let zip = Zip::open(&archive, &stop).unwrap().unwrap();
        let (last, folders) = zip.members().split_last().unwrap();
        assert_eq!(last.path, "top.txt");
        assert!(folders.iter().all(|folder| folder.is_dir));
        assert_eq!(folders[1].path, r"a\a");
    }

    #[test]
    fn names_in_an_unknown_code_page_are_left_to_windows() {
        let scratch = Scratch::new("zip-code-page");
        let archive = scratch.0.join("sample.zip");
        let stop = AtomicBool::new(false);
        for name in [&b"caf\x82.txt"[..], br"back\slash.txt"] {
            let mut old = item("", "x");
            old.name = name;
            old.flags = 0;
            pack(&archive, b"", &[item("plain.txt", "x"), old]);
            assert!(Zip::open(&archive, &stop).unwrap().is_none());
        }
    }

    #[test]
    fn members_are_read_up_to_the_limit() {
        let scratch = Scratch::new("zip-text");
        let archive = scratch.0.join("sample.zip");
        let long = "deflate ".repeat(500);
        let mut deflated = item("deflated.txt", &long);
        deflated.deflate = true;
        let mut locked = item("locked.txt", "password");
        locked.flags |= ENCRYPTED;
        // A program in front, as in a self-extracting archive, moves every offset.
        for lead in [&b""[..], b"MZ and the rest of a program"] {
            let items = [item("stored.txt", "stored"), deflated, locked];
            pack(&archive, lead, &items);
            [_, deflated, locked] = items;
            let stop = AtomicBool::new(false);
            let zip = Zip::open(&archive, &stop).unwrap().unwrap();
            let secret: Vec<_> = zip.members().iter().filter(|m| m.has_password()).collect();
            assert!(matches!(secret[..], [member] if member.name() == "locked.txt"));
            let read = |name: &str, limit| {
                let member = zip.members().iter().find(|m| m.name() == name).unwrap();
                zip.read(member, limit)
            };
            assert_eq!(read("stored.txt", 100).unwrap(), b"stored");
            assert_eq!(read("deflated.txt", 4000).unwrap(), long.as_bytes());
            assert_eq!(read("deflated.txt", 3999), None);
            assert_eq!(read("locked.txt", 100), None);
        }
    }

    #[test]
    fn damage_is_an_error_and_not_a_panic() {
        let scratch = Scratch::new("zip-damage");
        let archive = scratch.0.join("sample.zip");
        pack(
            &archive,
            b"",
            &[item("one.txt", "1"), item("two/three.txt", "23")],
        );
        let whole = std::fs::read(&archive).unwrap();
        let stop = AtomicBool::new(false);
        for cut in 0..whole.len() {
            std::fs::write(&archive, &whole[..cut]).unwrap();
            assert!(Zip::open(&archive, &stop).is_err());
        }
        for at in 0..whole.len() {
            for value in [0, 0x7F, 0xFF] {
                let mut bytes = whole.clone();
                bytes[at] = value;
                std::fs::write(&archive, &bytes).unwrap();
                if let Ok(Some(zip)) = Zip::open(&archive, &stop) {
                    for member in zip.members() {
                        let _ = zip.read(member, 1000);
                    }
                }
            }
        }
    }

    /// Compares both readers on real archives. Prints counts, never names.
    #[test]
    #[ignore = "set RSEXPLORER_ZIP_FOLDER to a folder of archives, which are only read"]
    fn real_archives_agree_with_windows() {
        let root = PathBuf::from(std::env::var_os("RSEXPLORER_ZIP_FOLDER").unwrap());
        let visibility = Visibility {
            show_hidden: true,
            show_protected: true,
        };
        let (mut same, mut left, mut failed) = (0, 0, 0);
        let (mut quick, mut slow) = (std::time::Duration::ZERO, std::time::Duration::ZERO);
        let mut folders = vec![root];
        while let Some(folder) = folders.pop() {
            for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                let (path, kind) = (file.path(), file.file_type().unwrap());
                if kind.is_dir() {
                    folders.push(path);
                } else if path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
                    && file
                        .metadata()
                        .is_ok_and(|m| crate::shell::content::readable(&m))
                {
                    let start = std::time::Instant::now();
                    let stop = AtomicBool::new(false);
                    let zip = Zip::open(&path, &stop);
                    quick += start.elapsed();
                    match zip {
                        Err(_) => failed += 1,
                        Ok(None) => left += 1,
                        Ok(Some(_)) => {
                            let start = std::time::Instant::now();
                            let theirs = from_windows(&path, visibility);
                            slow += start.elapsed();
                            let ours = from_index(&path).unwrap();
                            if ours == theirs {
                                same += 1;
                            } else {
                                let only = |a: &[Row], b: &[Row]| {
                                    a.iter().filter(|row| !b.contains(row)).count()
                                };
                                let names = |rows: &[Row]| {
                                    rows.iter().map(|r| r.0.clone()).collect::<HashSet<_>>()
                                };
                                eprintln!(
                                    "differs: {} ours, {} theirs, {} only ours, {} only theirs, same names: {}",
                                    ours.len(),
                                    theirs.len(),
                                    only(&ours, &theirs),
                                    only(&theirs, &ours),
                                    names(&ours) == names(&theirs)
                                );
                            }
                        }
                    }
                }
            }
        }
        eprintln!(
            "same {same}, left to Windows {left}, unreadable {failed}; {quick:.0?} against {slow:.0?}"
        );
    }
}
