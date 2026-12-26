//! Building a tree from a whole volume's records.

use super::{
    DIR, FIRST_USER_RECORD, Known, MORE, NONE, Named, Names, ROOT, ROOT_SEQ, Rec, Tree, encode, low_bits, number_in,
};
use crate::rough;
use crate::wtf8::Wtf8Buf;

/// Collects a whole volume's records as the MFT scan finds them, in any order.
pub(crate) struct Builder {
    recs: Vec<Rec>,
    /// Which records are in use, a bit for each: a name can come before the record it belongs to.
    used: Vec<u64>,
    further: Vec<Named>,
    names: Names,
    known: Known,
    /// Room for a name.
    stored: Vec<u8>,
}

impl std::fmt::Debug for Builder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Builder")
            .field("records", &self.recs.len())
            .finish_non_exhaustive()
    }
}

impl Builder {
    /// A builder for a volume of `records` MFT records, with the root folder in place.
    pub(crate) fn new(records: usize) -> Self {
        let mut builder = Builder {
            recs: vec![Rec::UNUSED; records],
            used: vec![0; records.div_ceil(64)],
            further: Vec::new(),
            names: Names::default(),
            // About one different name to every four or five records of a system drive.
            known: Known::for_names(records / 5),
            stored: Vec::new(),
        };
        // The root is there even if its record can't be read, so the drive's top folders keep their
        // parent: record 5, sequence 5 on every NTFS volume.
        builder.record(ROOT, ROOT_SEQ, true, 0);
        builder
    }

    /// Record `n`, if it's one of the records scanned: an extension record naming a base record
    /// beyond them (a damaged disk) must not make room for billions of records.
    fn slot(&mut self, n: u32) -> Option<&mut Rec> {
        if n < FIRST_USER_RECORD && n != ROOT {
            return None;
        }
        self.recs.get_mut(n as usize)
    }

    /// A base record in use.
    pub(crate) fn record(&mut self, n: u32, seq: u16, dir: bool, modified: i64) {
        if let Some(rec) = self.slot(n) {
            rec.day = rough::day(modified);
            rec.flags = low_bits(seq) | if dir { DIR } else { 0 };
            self.used[n as usize / 64] |= 1 << (n % 64);
        }
    }

    /// The unnamed data stream's size, from the base record or one of its extension records.
    pub(crate) fn size(&mut self, n: u32, size: u64) {
        if let Some(rec) = self.slot(n) {
            rec.size = rough::size(size);
        }
    }

    /// A name of record `n` (from the base record or an extension record).
    pub(crate) fn name(&mut self, n: u32, parent: u64, name: &Wtf8Buf) {
        let parent = number_in(parent);
        if n == ROOT || parent == n || self.slot(n).is_none() {
            return;
        }
        encode(name.as_bytes(), &mut self.stored);
        let name = self.known.place(&mut self.names, &self.stored);
        let rec = &mut self.recs[n as usize];
        if rec.name == NONE {
            (rec.parent, rec.name) = (parent, name);
        } else {
            self.further.push(Named { rec: n, parent, name });
        }
    }

    /// The tree of all that was collected.
    pub(crate) fn finish(mut self) -> Tree {
        drop(self.known);
        for (n, rec) in self.recs.iter_mut().enumerate() {
            let used = self.used[n / 64] & (1 << (n % 64)) != 0;
            if !used || rec.name == NONE && n != ROOT as usize {
                *rec = Rec::UNUSED;
            } else if rec.dir() {
                rec.size = 0;
            }
        }
        self.further.retain(|further| self.recs[further.rec as usize].named());
        for further in &self.further {
            self.recs[further.rec as usize].set(MORE, true);
        }
        Tree::from_parts(self.recs, self.further.into_iter().collect(), self.names)
    }
}
