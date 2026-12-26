//! The index of one NTFS volume. By MFT record number it holds where every file and folder is and what it is called, with
//! its size and last change as far as a search needs them to rule it out (`rough`), all kept current as changes arrive.

#![forbid(unsafe_code)]

use crate::query::Matcher;
use crate::usn::Change;
use crate::wtf8::Wtf8Buf;
use crate::{num, rough};
use std::collections::{BTreeSet, HashMap};
use std::hash::{BuildHasherDefault, Hasher};

mod builder;
mod names;
mod paths;
mod search;
#[cfg(test)]
pub(crate) mod tests;

pub(crate) use builder::Builder;
use names::{Known, encode};
pub(crate) use names::{Names, SEGMENT};
pub(crate) use paths::Paths;

/// No record, no folder or no name.
pub(crate) const NONE: u32 = u32::MAX;

/// How many folders one task of a search keeps what it knows of (`reachable`) before it forgets them.
const REACHED_KEPT: usize = 4096;

/// The root folder's MFT record.
pub(crate) const ROOT: u32 = 5;
/// The root's sequence number, as on NTFS (record 5, sequence 5).
pub(crate) const ROOT_SEQ: u16 = 5;

/// Records below this are NTFS's own metadata ($MFT, $`LogFile`, $Extend…), except the root.
pub(crate) const FIRST_USER_RECORD: u32 = 16;

/// A parent chain deeper than this means corruption, such as a cycle: a path has 32,767 characters at most, and
/// each folder takes two of them.
const MAX_DEPTH: usize = 1 << 14;

/// Flag of a record that is a folder.
const DIR: u8 = 1;

/// Flag of a file whose folder may tell another size or date than the file's own record does ([`Change`]). A search
/// goes by what the folder tells, so no size and no date rules it out.
const UNSURE: u8 = 2;

/// Flag of a file with more names than the one in its record: the rest are in [`Tree::further`].
const MORE: u8 = 4;

/// The other bits of the flags hold the low ones of the sequence number, which NTFS raises by one whenever it gives a
/// record to another file.
const SEQ: u8 = 0xF8;

/// A file record. There is one per MFT record, used or not, which is millions on a system drive, so it is packed into 12
/// bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rec {
    /// The record number of the folder it is in, by its first name.
    parent: u32,
    /// Where its first name is in [`Tree::names`]. `NONE` for the root and for a record not in use.
    name: u32,
    /// The day it was last changed (`rough::day`).
    day: u16,
    /// The class of its size (`rough::size`), 0 for a folder.
    size: u8,
    flags: u8,
}

impl Rec {
    /// A record not in use.
    pub(crate) const UNUSED: Rec = Rec {
        parent: NONE,
        name: NONE,
        day: 0,
        size: 0,
        flags: 0,
    };

    /// The bytes it is saved as.
    pub(crate) const BYTES: usize = 12;

    /// Whether the record is a folder.
    pub(crate) fn dir(&self) -> bool {
        self.flags & DIR != 0
    }

    /// Whether it has a name, and so can be found.
    fn named(&self) -> bool {
        self.name != NONE
    }

    fn unsure(&self) -> bool {
        self.flags & UNSURE != 0
    }

    /// Whether it has names in [`Tree::further`].
    pub(crate) fn more(&self) -> bool {
        self.flags & MORE != 0
    }

    fn set(&mut self, flag: u8, on: bool) {
        self.flags = if on { self.flags | flag } else { self.flags & !flag };
    }

    /// Whether this is the file that had the sequence number `seq`, and not another that took its record since.
    fn is(&self, seq: u16) -> bool {
        self.flags & SEQ == low_bits(seq)
    }

    pub(crate) fn to_bytes(self) -> [u8; Rec::BYTES] {
        let mut bytes = [0; Rec::BYTES];
        bytes[..4].copy_from_slice(&self.parent.to_le_bytes());
        bytes[4..8].copy_from_slice(&self.name.to_le_bytes());
        bytes[8..10].copy_from_slice(&self.day.to_le_bytes());
        bytes[10..].copy_from_slice(&[self.size, self.flags]);
        bytes
    }

    pub(crate) fn from_bytes([a, b, c, d, e, f, g, h, i, j, size, flags]: [u8; Rec::BYTES]) -> Rec {
        Rec {
            parent: u32::from_le_bytes([a, b, c, d]),
            name: u32::from_le_bytes([e, f, g, h]),
            day: u16::from_le_bytes([i, j]),
            size,
            flags,
        }
    }
}

/// What the flags hold of a sequence number.
fn low_bits(seq: u16) -> u8 {
    (seq.to_le_bytes()[0] << SEQ.trailing_zeros()) & SEQ
}

/// A name of a file or folder: a file has one for each of its hard links.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Named {
    /// Its record.
    pub rec: u32,
    /// The record number of the folder the name is in.
    pub parent: u32,
    /// Where the name is in [`Tree::names`].
    pub name: u32,
}

/// Record numbers spread evenly enough that a hash of one multiply suffices.
#[derive(Default)]
pub(crate) struct RecordHasher(u64);

impl Hasher for RecordHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(8) ^ u64::from(b)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
    }

    fn write_u32(&mut self, n: u32) {
        self.0 = u64::from(n).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

/// A map keyed by record number.
pub(crate) type IdMap<T = u32> = HashMap<u32, T, BuildHasherDefault<RecordHasher>>;

/// The state of a file record, re-read after the journal reports a change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RecordState {
    /// The record's sequence number.
    pub seq: u16,
    /// Whether it is a folder.
    pub dir: bool,
    /// Last write time as a FILETIME.
    pub modified: i64,
    /// The unnamed data stream's size. Ignored for folders.
    pub size: u64,
    /// Every name as (parent's file reference, name): one per hard link, DOS 8.3 aliases left out.
    pub names: Vec<(u64, Wtf8Buf)>,
    /// What the journal says happened to it.
    pub change: Change,
}

/// Splits a 64-bit file reference into the record number and its sequence number.
pub(crate) fn split_ref(reference: u64) -> (u64, u16) {
    (reference & 0xFFFF_FFFF_FFFF, (reference >> 48) as u16)
}

/// The record number in a file reference, `NONE` for one that no drive has.
fn number_in(reference: u64) -> u32 {
    u32::try_from(split_ref(reference).0).unwrap_or(NONE)
}

/// A file reference of record `number` with sequence number `seq`, the inverse of `split_ref`.
#[cfg(any(test, fuzzing, feature = "rehearsal"))]
pub(crate) fn make_ref(number: u32, seq: u16) -> u64 {
    u64::from(number) | (u64::from(seq) << 48)
}

/// The index of one volume.
#[derive(Default)]
pub(crate) struct Tree {
    pub(crate) recs: Vec<Rec>,
    /// The names of the files that have several, but for the one in the record.
    pub(crate) further: BTreeSet<Named>,
    pub(crate) names: Names,
    /// Bytes of `names` that belong to names that are gone.
    garbage: usize,
    /// Files and folders with a name.
    files: u64,
    folders: u64,
}

// The counts, not the records: a volume's tree holds millions.
impl std::fmt::Debug for Tree {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tree")
            .field("files", &self.files)
            .field("folders", &self.folders)
            .field("records", &self.recs.len())
            .finish_non_exhaustive()
    }
}

/// A search over one volume.
#[derive(Debug)]
pub(crate) struct Search<'a> {
    pub matcher: &'a Matcher,
    /// The folder to search below, a record number; ROOT for the whole volume.
    pub scope: u32,
    /// Everything below the folder, or only what is right inside it.
    pub deep: bool,
}

/// The size of a tree.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TreeStats {
    /// Files with a name.
    pub files: u64,
    /// Folders with a name.
    pub folders: u64,
    /// Bytes of memory the tree holds, an estimate.
    pub memory: u64,
}

impl Tree {
    /// A tree of parts that were saved. `None` when they don't fit together: everything a search follows must stay in
    /// bounds, whatever they say.
    pub(crate) fn from_saved(recs: Vec<Rec>, further: Vec<Named>, names: Vec<Vec<u8>>) -> Option<Tree> {
        let (names, places) = Names::from_segments(names)?;
        let whole = |(n, rec): (usize, &Rec)| match rec.name {
            NONE => *rec == Rec::UNUSED || n == ROOT as usize && !rec.more(),
            name => places.contains(name),
        };
        let has_more = |further: &Named| recs.get(further.rec as usize).is_some_and(Rec::more);
        let fits = recs.iter().enumerate().all(whole)
            && further.is_sorted_by(|a, b| a < b)
            && further
                .iter()
                .all(|further| has_more(further) && places.contains(further.name))
            && further.chunk_by(|a, b| a.rec == b.rec).count() == recs.iter().filter(|rec| rec.more()).count();
        fits.then(|| Tree::from_parts(recs, further.into_iter().collect(), names))
    }

    /// A tree of parts that fit together.
    fn from_parts(recs: Vec<Rec>, further: BTreeSet<Named>, names: Names) -> Tree {
        let mut tree = Tree {
            recs,
            further,
            names,
            ..Tree::default()
        };
        // Files with the same name share it, so each counts once.
        let mut counted = tree.names.no_places();
        let mut live = 0;
        let used = tree.recs.iter().map(|rec| rec.name).filter(|&name| name != NONE);
        for name in used.chain(tree.further.iter().map(|further| further.name)) {
            if counted.insert(name) {
                live += tree.names.stored(name).len();
            }
        }
        tree.garbage = tree.names.len().saturating_sub(live);
        for rec in &tree.recs {
            count(rec, &mut tree.files, &mut tree.folders, 1);
        }
        tree
    }

    /// The record `n`, `None` past the last one.
    pub(crate) fn rec(&self, n: u32) -> Option<&Rec> {
        self.recs.get(n as usize)
    }

    /// The folder that a file reference names, when the index holds that very folder.
    pub(crate) fn folder(&self, reference: u64) -> Option<u32> {
        let number = number_in(reference);
        let (_, seq) = split_ref(reference);
        self.rec(number).filter(|rec| rec.dir() && rec.is(seq)).map(|_| number)
    }

    /// The names of record `n`.
    pub(crate) fn names_of(&self, n: u32) -> impl Iterator<Item = Named> + '_ {
        let rec = self.rec(n).copied().unwrap_or(Rec::UNUSED);
        let first = rec.named().then_some(Named {
            rec: n,
            parent: rec.parent,
            name: rec.name,
        });
        let further = rec.more().then(|| self.further_of(n, n));
        first.into_iter().chain(further.into_iter().flatten().copied())
    }

    /// The names of the records from `first` to `last` that are not in the records themselves, record by record.
    fn further_of(&self, first: u32, last: u32) -> std::collections::btree_set::Range<'_, Named> {
        let at = |rec, end| Named {
            rec,
            parent: end,
            name: end,
        };
        self.further.range(at(first, 0)..=at(last, NONE))
    }

    /// Sets record `n` to `state`, for a new file, a renamed one, a move or a size change. One without a name is dropped:
    /// it can't be found.
    pub(crate) fn set_record(&mut self, n: u32, state: &RecordState) {
        if n < FIRST_USER_RECORD && n != ROOT {
            return;
        }
        if self.recs.len() <= n as usize {
            let missing = n as usize + 1 - self.recs.len();
            // These arrays live as long as the service, so doubling would waste most of a copy.
            if self.recs.capacity() - self.recs.len() < missing {
                self.recs.reserve_exact(missing.max(self.recs.len() / 32).max(4096));
            }
            self.recs.resize(n as usize + 1, Rec::UNUSED);
        }
        let mut rec = Rec {
            day: rough::day(state.modified),
            size: if state.dir { 0 } else { rough::size(state.size) },
            flags: low_bits(state.seq) | if state.dir { DIR } else { 0 },
            ..Rec::UNUSED
        };
        if n == ROOT {
            self.recs[n as usize] = rec;
            return;
        }
        let before = self.recs[n as usize];
        let had: Vec<Named> = self.names_of(n).collect();
        let mut names: Vec<Named> = Vec::with_capacity(state.names.len());
        for (parent, name) in &state.names {
            let parent = number_in(*parent);
            if parent == n {
                continue;
            }
            // A name that stays, or moves with the file, is where it was.
            let same = |had: &&Named| self.names.get(had.name).bytes == name.as_bytes();
            let at = had.iter().find(same).map(|had| had.name);
            let name = at.unwrap_or_else(|| {
                let mut stored = Vec::new();
                encode(name.as_bytes(), &mut stored);
                self.names.push(&stored)
            });
            names.push(Named { rec: n, parent, name });
        }
        for gone in had.iter().filter(|had| !names.iter().any(|new| new.name == had.name)) {
            // Counted as unused even if other files share the name. Compacting corrects the count.
            self.garbage += self.names.stored(gone.name).len();
        }
        for old in had.iter().skip(1) {
            self.further.remove(old);
        }
        self.further.extend(names.iter().skip(1));
        if let Some(first) = names.first() {
            (rec.parent, rec.name) = (first.parent, first.name);
            rec.set(MORE, names.len() > 1);
            // Another file can have had the record.
            let was = if before.is(state.seq) { before } else { Rec::UNUSED };
            unsure_after(&mut rec, was, state.change);
        } else {
            rec = Rec::UNUSED;
        }
        self.recs[n as usize] = rec;
        count(&before, &mut self.files, &mut self.folders, -1);
        count(&rec, &mut self.files, &mut self.folders, 1);
    }

    /// Takes in what the journal says of file `n`, whose record was read since.
    pub(crate) fn note(&mut self, n: u32, change: Change) {
        if let Some(rec) = self.recs.get_mut(n as usize).filter(|rec| rec.named()) {
            unsure_after(rec, *rec, change);
        }
    }

    /// Drops a deleted file or folder.
    pub(crate) fn remove_record(&mut self, n: u32) {
        if n != ROOT && self.rec(n).is_some_and(Rec::named) {
            self.set_record(n, &RecordState::default());
        }
    }

    /// Whether enough names are gone for the rest to be worth writing anew.
    pub(crate) fn needs_compact(&self) -> bool {
        self.garbage >= SEGMENT && self.garbage >= self.names.len() / 4
    }

    /// Writes the names anew, only those in use, and each of them once.
    pub(crate) fn compact(&mut self) {
        let old = std::mem::take(&mut self.names);
        let mut known = Known::for_names(self.recs.len() / 4);
        let mut place = |name| known.place(&mut self.names, old.stored(name));
        for rec in self.recs.iter_mut().filter(|rec| rec.named()) {
            rec.name = place(rec.name);
        }
        let further = std::mem::take(&mut self.further);
        self.further = further
            .into_iter()
            .map(|further| Named {
                name: place(further.name),
                ..further
            })
            .collect();
        self.garbage = 0;
    }

    /// What each part takes, for the measurements.
    #[cfg(test)]
    pub(crate) fn parts(&self) -> String {
        let mb = |bytes: usize| bytes as f64 / 1_048_576.0;
        format!(
            "records {:.1} MB, names {:.1} MB, further names {:.1} MB",
            mb(self.recs.capacity() * size_of::<Rec>()),
            mb(self.names.memory()),
            mb(self.further.len() * FURTHER)
        )
    }

    /// The counts and memory of the tree.
    pub(crate) fn stats(&self) -> TreeStats {
        TreeStats {
            files: self.files,
            folders: self.folders,
            memory: (self.recs.capacity() * size_of::<Rec>() + self.names.memory() + self.further.len() * FURTHER)
                as u64,
        }
    }
}

/// What a name in [`Tree::further`] takes, about: 12 bytes, and its share of a node.
const FURTHER: usize = 16;

/// Sets whether `rec`, a file that was `before`, is one that its folders may tell another size or date of.
///
/// While a program that wrote to it has it open, the journal says nothing of what it goes on writing, and the folder is
/// told now and then: when the file is flushed, or when another program closes it. Once it is closed both are right again.
/// But only the folder through which it was opened is told, so where a file has several names the others keep what they had
/// until it is opened there. The name through which it was written can be the one that goes, too: compilers write a file,
/// give it another name and delete the first. So it counts whether it has, had or got several names since `before`. Once it
/// is written and closed with only one, that one is right.
fn unsure_after(rec: &mut Rec, before: Rec, change: Change) {
    let several = rec.more() || before.more() || change.linked;
    rec.set(
        UNSURE,
        !rec.dir() && (change.open || several && (change.written || before.unsure())),
    );
}
/// Counts `rec` in or out by `one`, if it has a name.
fn count(rec: &Rec, files: &mut u64, folders: &mut u64, one: i64) {
    if rec.named() {
        let of = if rec.dir() { folders } else { files };
        *of = of.saturating_add_signed(one);
    }
}

/// The places in [`Names`] that something is known of, a bit for each.
pub(crate) struct Places(Vec<u64>);

impl Places {
    /// Adds a place. False if it was there.
    fn insert(&mut self, at: u32) -> bool {
        let bit = 1 << (at % 64);
        let word = &mut self.0[at as usize / 64];
        let new = *word & bit == 0;
        *word |= bit;
        new
    }

    pub(crate) fn contains(&self, at: u32) -> bool {
        self.0
            .get(at as usize / 64)
            .is_some_and(|word| word & (1 << (at % 64)) != 0)
    }
}

/// A position as the index numbers it.
fn position(n: usize) -> u32 {
    num::index_u32(n)
}
