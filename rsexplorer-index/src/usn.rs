//! USN change journal records as `FSCTL_READ_USN_JOURNAL` returns them, and the file records a batch touched.
//! The index doesn't replay the changes the records describe. It rereads each touched record as it is now,
//! which gives the same result however often or late a change is seen. Only what a file's folders can know of it is
//! told by the changes alone ([`Change`]).

#![forbid(unsafe_code)]
#![deny(clippy::indexing_slicing)]
#![deny(clippy::cast_possible_truncation, clippy::cast_possible_wrap, clippy::cast_sign_loss)]

use crate::le::{i64_at, u16_at, u32_at, u64_at};
use crate::tree::{FIRST_USER_RECORD, IdMap, ROOT, split_ref};

/// The file or folder was created (`USN_REASON_FILE_CREATE`).
pub(crate) const REASON_FILE_CREATE: u32 = 0x0000_0100;
/// The file or folder was deleted (`USN_REASON_FILE_DELETE`).
pub(crate) const REASON_FILE_DELETE: u32 = 0x0000_0200;
/// The record carries the name before a rename (`USN_REASON_RENAME_OLD_NAME`).
pub(crate) const REASON_RENAME_OLD_NAME: u32 = 0x0000_1000;
/// The record carries the name after a rename (`USN_REASON_RENAME_NEW_NAME`).
pub(crate) const REASON_RENAME_NEW_NAME: u32 = 0x0000_2000;
/// A hard link was added or removed (`USN_REASON_HARD_LINK_CHANGE`).
pub(crate) const REASON_HARD_LINK_CHANGE: u32 = 0x0001_0000;
/// The last handle to the file was closed, which ends a series of changes (`USN_REASON_CLOSE`).
pub(crate) const REASON_CLOSE: u32 = 0x8000_0000;

/// Changes to a file's size or dates (`USN_REASON_DATA_OVERWRITE`, `_EXTEND` and `_TRUNCATION`, `_BASIC_INFO_CHANGE`).
const WRITTEN: u32 = 0x1 | 0x2 | 0x4 | 0x8000;

/// Changes that add or remove a name in a folder, and so change the folder too.
const NAME_CHANGES: u32 =
    REASON_FILE_CREATE | REASON_FILE_DELETE | REASON_RENAME_OLD_NAME | REASON_RENAME_NEW_NAME | REASON_HARD_LINK_CHANGE;

/// One change journal record, from a `USN_RECORD_V2` or `USN_RECORD_V3`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UsnRecord {
    /// File reference of the file that changed.
    pub file: u64,
    /// File reference of the folder it was in at the time.
    pub parent: u64,
    /// When the change was recorded (FILETIME).
    pub time: i64,
    /// `USN_REASON_*` bits, which accumulate until the file is closed.
    pub reason: u32,
}

/// One `USN_RECORD_V2`, or a V3 (128-bit file IDs, of which NTFS uses the low 64 bits). The name in it is passed
/// over: the index reads each changed file's names from its record.
fn parse_record(r: &[u8]) -> Option<UsnRecord> {
    let (file, parent, rest) = match u16_at(r, 4)? {
        2 => (u64_at(r, 8)?, u64_at(r, 16)?, 24),
        3 => (u64_at(r, 8)?, u64_at(r, 24)?, 40),
        _ => return None,
    };
    // A record whose name doesn't fit in it was not read whole.
    let (len, offset) = (usize::from(u16_at(r, rest + 32)?), usize::from(u16_at(r, rest + 34)?));
    r.get(offset..offset + len)?;
    Some(UsnRecord {
        time: i64_at(r, rest + 8)?,
        reason: u32_at(r, rest + 16)?,
        file,
        parent,
    })
}

/// A page of journal output: the USN to continue from, the records, and how many records in the page couldn't be
/// read: one whose length runs past the page (which ends it), or one whose fields don't parse (which is skipped and
/// the rest read).
pub(crate) fn parse_page(page: &[u8]) -> Option<(i64, Vec<UsnRecord>, usize)> {
    let next = i64_at(page, 0)?;
    let mut records = Vec::new();
    let mut lost = 0;
    let mut at = 8;
    // Less than a record's own length and version is no record.
    while let Some(len) = u32_at(page, at).filter(|_| at + 8 <= page.len()) {
        let len = len as usize;
        let Some(record) = page.get(at..at + len).filter(|_| len >= 8) else {
            lost += 1;
            break;
        };
        match parse_record(record) {
            Some(record) => records.push(record),
            None => lost += 1,
        }
        at += len;
    }
    Some((next, records, lost))
}

/// How soon after a file was closed it can be linked for the two to be one moment, in the 100 ns ticks of a FILETIME. The
/// journal's clock is a coarse one, and a busy PC can stop a program between any two of its steps.
const ONE_MOMENT: i64 = 500_000;

/// How soon after its first change a file must be closed for the journal to mean it, five minutes in the same ticks. Of a
/// file that stays open NTFS says after a quarter of an hour or more that it is closed, too.
const SURELY_CLOSED: i64 = 3_000_000_000;

/// What the journal says of a file that its folders may not know.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Change {
    /// A program that changed it may still have it open. NTFS notes each sort of change once until the file is closed, so
    /// however much it grows, the journal says no more.
    pub open: bool,
    /// Its size or dates changed. If it has several names, not each of their folders was told.
    pub written: bool,
    /// It got another name or lost one (hard links).
    pub linked: bool,
    /// It was made since the journal is read, and has only the name it was made with.
    pub single: bool,
    /// When its changes began, until the journal says that it is closed.
    pub begun: Option<i64>,
    /// When the journal last spoke of it.
    pub time: i64,
}

impl Change {
    /// What is known of the file after `record`, too.
    fn after(self, record: &UsnRecord) -> Change {
        let has = |reasons: u32| record.reason & reasons != 0;
        let linked = has(REASON_HARD_LINK_CHANGE);
        // The reasons add up until the file is closed, so all of them say that it is being made.
        let made = has(REASON_FILE_CREATE) && !linked;
        let before = if made { Change::default() } else { self };
        // The folder of a new name is told what the file's only folder was told last. That is right once the file was
        // closed. But when a file that is still open gets a new name, NTFS ends the changes until then in the same moment, as
        // if it were closed, and says nothing when it really is.
        let told = linked && before.single && !before.open && record.time.saturating_sub(before.time) > ONE_MOMENT;
        let closed = has(REASON_CLOSE);
        let surely = |begun| record.time.saturating_sub(begun) < SURELY_CLOSED;
        Change {
            open: !closed || has(WRITTEN) && !self.begun.is_some_and(surely),
            written: before.written && !told || has(WRITTEN),
            linked: before.linked || linked,
            single: made || before.single && !linked,
            begun: (!closed).then(|| self.begun.unwrap_or(record.time)),
            time: record.time,
        }
    }
}

/// Takes in `records`: adds what they say of each file to `said`, and to `touched` every file record that they name, the
/// changed files and the folders that gained or lost a name, with whether the index may not have it as it is. `since`, when
/// given, is the FILETIME from which on that may be: a file changed before that is not to be read again.
pub(crate) fn touch(touched: &mut IdMap<bool>, said: &mut IdMap<Change>, records: &[UsnRecord], since: Option<i64>) {
    let known = |reference: u64| {
        let number = u32::try_from(split_ref(reference).0).ok()?;
        (number != u32::MAX && (number >= FIRST_USER_RECORD || number == ROOT)).then_some(number)
    };
    for record in records {
        let recent = since.is_none_or(|since| record.time >= since);
        if let Some(number) = known(record.file) {
            *touched.entry(number).or_default() |= recent;
            let change = said.entry(number).or_default();
            *change = change.after(record);
        }
        if recent
            && record.reason & NAME_CHANGES != 0
            && let Some(folder) = known(record.parent)
        {
            touched.insert(folder, true);
        }
    }
}
