//! The names of a volume's files, one after another, with the folded form that matching reads beside those that need it.

use super::{NONE, Places, position};
use crate::query::Name;
use crate::{fold, num, wtf8};

/// Names are kept in pieces of this size, and none lies across two. So they grow without being copied, and hardly any room
/// is held that no name is in. Windows takes a piece back as soon as it is dropped.
pub(crate) const SEGMENT: usize = 1 << 20;

/// The part of a name's first two bytes that is its length. NTFS names have at most 255 UTF-16 units, so 765 bytes of
/// WTF-8.
const LEN: u16 = 0x0FFF;

/// Flag of a name that isn't ASCII: its folded form follows it, after its own length.
const FOLDED: u16 = 0x4000;

/// Flag of a name with a character that fold.rs doesn't know. It has no folded form, and nothing rules it out.
const LOOSE: u16 = 0x8000;

/// Names, each known by where it is: its piece, and its place in that.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub(crate) struct Names {
    segments: Vec<Vec<u8>>,
}

/// Writes to `stored` what is kept of WTF-8 `name`: its length and flags, the name, and its folded form if it isn't ASCII.
pub(super) fn encode(name: &[u8], stored: &mut Vec<u8>) {
    let name = wtf8::truncated(name, LEN as usize);
    let len = name.len() as u16;
    stored.clear();
    stored.extend_from_slice(&len.to_le_bytes());
    stored.extend_from_slice(name);
    if name.is_ascii() {
        return;
    }
    // No folded form is longer than the length can say: a character folds to two at most.
    let folded = fold::name(&wtf8::lossy(name));
    let flag = match folded.and_then(|text| Some((u16::try_from(text.len()).ok()?, text))) {
        Some((len, text)) => {
            stored.extend_from_slice(&len.to_le_bytes());
            stored.extend_from_slice(text.as_bytes());
            FOLDED
        }
        None => LOOSE,
    };
    stored[..2].copy_from_slice(&(len | flag).to_le_bytes());
}

/// The name that `bytes` starts with, and how many of them it takes. `None` when they hold no whole one.
fn read(bytes: &[u8]) -> Option<(Name<'_>, usize)> {
    let (head, rest) = bytes.split_first_chunk::<2>()?;
    let head = u16::from_le_bytes(*head);
    let (name, rest) = rest.split_at_checked((head & LEN) as usize)?;
    let folded = if head & FOLDED == 0 {
        None
    } else {
        let (len, rest) = rest.split_first_chunk::<2>()?;
        Some(rest.get(..u16::from_le_bytes(*len) as usize)?)
    };
    let len = 2 + name.len() + folded.map_or(0, |folded| 2 + folded.len());
    let loose = head & LOOSE != 0;
    Some((
        Name {
            bytes: name,
            folded,
            loose,
        },
        len,
    ))
}

impl Names {
    /// The bytes from the place `at` to the end of its piece.
    fn bytes_from(&self, at: u32) -> &[u8] {
        let at = at as usize;
        &self.segments[at / SEGMENT][at % SEGMENT..]
    }

    /// The name at `at`, which `push` gave.
    pub(crate) fn get(&self, at: u32) -> Name<'_> {
        read(self.bytes_from(at)).expect("a whole name is where one was put").0
    }

    /// All that is kept of the name at `at`.
    pub(super) fn stored(&self, at: u32) -> &[u8] {
        let bytes = self.bytes_from(at);
        &bytes[..read(bytes).expect("a whole name is where one was put").1]
    }

    /// Adds a name as `encode` gives it, and says where it is.
    pub(super) fn push(&mut self, stored: &[u8]) -> u32 {
        if self
            .segments
            .last()
            .is_none_or(|last| last.len() + stored.len() > SEGMENT)
        {
            self.segments.push(Vec::with_capacity(SEGMENT));
        }
        let before = (self.segments.len() - 1) * SEGMENT;
        let last = self.segments.last_mut().expect("there is one now");
        let at = position(before + last.len());
        last.extend_from_slice(stored);
        at
    }

    /// The bytes that hold names.
    pub(super) fn len(&self) -> usize {
        self.segments.iter().map(Vec::len).sum()
    }

    pub(super) fn memory(&self) -> usize {
        self.segments.iter().map(Vec::capacity).sum()
    }

    /// The pieces, to be saved.
    pub(crate) fn segments(&self) -> &[Vec<u8>] {
        &self.segments
    }

    /// Names that were saved in these pieces, and where each of them starts. `None` when they don't hold one whole name
    /// after another.
    pub(crate) fn from_segments(segments: Vec<Vec<u8>>) -> Option<(Names, Places)> {
        let names = Names { segments };
        let mut places = names.no_places();
        for (n, segment) in names.segments.iter().enumerate() {
            let mut at = 0;
            while at < segment.len() {
                let (name, len) = read(&segment[at..])?;
                // A name is read by its folded form, or is known to have none.
                if name.loose && name.folded.is_some() || !wtf8::is_wtf8(name.bytes) {
                    return None;
                }
                places.insert(position(n * SEGMENT + at));
                at += len;
            }
        }
        Some((names, places))
    }

    /// Room to mark any of its places, and none of them marked.
    pub(super) fn no_places(&self) -> Places {
        Places(vec![0; self.segments.len() * SEGMENT / 64])
    }
}

/// Which names are stored already, so that files with the same name share it: a system drive has three files or more to
/// every different name. It is only kept while many names are added.
pub(super) struct Known {
    /// Where names are, each at a slot that its bytes lead to or one of the next: open addressing, at most three quarters
    /// full.
    slots: Vec<u32>,
    used: usize,
}

impl Known {
    /// With room for about `names` different ones.
    pub(super) fn for_names(names: usize) -> Known {
        Known {
            slots: vec![NONE; (names * 4 / 3 + 1).next_power_of_two().max(1 << 12)],
            used: 0,
        }
    }

    /// Where `stored` is in `names`, after adding it if it wasn't there.
    pub(super) fn place(&mut self, names: &mut Names, stored: &[u8]) -> u32 {
        if self.used * 4 >= self.slots.len() * 3 {
            let wider = vec![NONE; self.slots.len() * 2];
            for at in std::mem::replace(&mut self.slots, wider) {
                if at != NONE {
                    let slot = self.find(names, names.stored(at));
                    self.slots[slot] = at;
                }
            }
        }
        let slot = self.find(names, stored);
        if self.slots[slot] == NONE {
            self.slots[slot] = names.push(stored);
            self.used += 1;
        }
        self.slots[slot]
    }

    /// The slot that holds `stored`, or the free one where it belongs.
    fn find(&self, names: &Names, stored: &[u8]) -> usize {
        let mut slot = slot_of(stored, self.slots.len());
        while self.slots[slot] != NONE && names.stored(self.slots[slot]) != stored {
            slot = (slot + 1) & (self.slots.len() - 1);
        }
        slot
    }
}

/// Where a stored name goes in a table of `slots` (a power of two): a hash of its bytes, by words.
fn slot_of(stored: &[u8], slots: usize) -> usize {
    const K: u64 = 0x9E37_79B9_7F4A_7C15;
    let (words, rest) = stored.as_chunks::<8>();
    let mut tail = [0u8; 8];
    tail[..rest.len()].copy_from_slice(rest);
    let hash = words.iter().chain([&tail]).fold(stored.len() as u64, |h, w| {
        (h.rotate_left(5) ^ u64::from_le_bytes(*w)).wrapping_mul(K)
    });
    num::usize_from_u64(hash >> (64 - slots.trailing_zeros()))
}
