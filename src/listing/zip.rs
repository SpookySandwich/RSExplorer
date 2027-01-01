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
