//! Saves a volume's index to disk and loads it back, so a restart replays only the journal since the
//! snapshot instead of reading the whole MFT again.
//!
//! Layout (little-endian): magic, format version, four unused bytes, volume serial number, journal id and next USN
//! the index is current to, how many records and further names there are and how many bytes the names take, then the
//! records and the further names (12 bytes each), the names in their pieces, each with its length before it, and a checksum
//! of everything before that.

#![forbid(unsafe_code)]
#![deny(clippy::indexing_slicing)]
#![cfg_attr(
    not(test),
    deny(clippy::cast_possible_truncation, clippy::cast_possible_wrap, clippy::cast_sign_loss)
)]

use crate::tree::{Named, Rec, SEGMENT, Tree};
use crate::{le, num};
use std::fs;
use std::io::{self, IntoInnerError, Write};
use std::path::Path;

const MAGIC: &[u8; 8] = b"RSXINDEX";
/// Bumped whenever the meaning of the arrays changes, and whenever fold.rs folds a name to another text or rough.rs puts a
/// size or date elsewhere: their forms are in the snapshot. So is which files the index doubts (`Rec`). A snapshot of another
/// format is not read, and the drive is read again.
const FORMAT: u32 = 3;
pub(crate) const HEADER: usize = 8 + 4 + 4 + 8 * 3 + 8 * 3;
/// The bytes of a further name: its record, its folder and where it is.
const FURTHER: usize = 12;

/// What a snapshot records about the volume and the moment it was saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Meta {
    /// The volume's serial number, to tell a snapshot of another volume.
    pub volume_serial: u64,
    /// The change journal's id, which differs once the journal is recreated.
    pub journal_id: u64,
    /// The journal position the index is current to.
    pub next_usn: i64,
}

/// A checksum that mixes the words in order, fast enough to be negligible next to the disk.
#[derive(Default)]
pub(crate) struct Checksum {
    hash: u64,
    pending: Vec<u8>,
}

impl Checksum {
    pub(crate) fn update(&mut self, mut bytes: &[u8]) {
        if !self.pending.is_empty() {
            let (first, rest) = bytes.split_at((8 - self.pending.len()).min(bytes.len()));
            self.pending.extend_from_slice(first);
            bytes = rest;
            if let Some(&word) = self.pending.first_chunk::<8>() {
                self.mix(u64::from_le_bytes(word));
                self.pending.clear();
            }
        }
        let (words, rest) = bytes.as_chunks::<8>();
        for word in words {
            self.mix(u64::from_le_bytes(*word));
        }
        self.pending.extend_from_slice(rest);
    }

    fn mix(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(23) ^ word).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }

    pub(crate) fn finish(mut self) -> u64 {
        let mut last = [0u8; 8];
        for (to, from) in last.iter_mut().zip(&self.pending) {
            *to = *from;
        }
        self.mix(u64::from_le_bytes(last) ^ self.pending.len() as u64);
        self.hash
    }
}

/// Writes the snapshot to `path` atomically (a temporary file, then a rename).
///
/// # Errors
///
/// Any error from creating, writing or syncing the temporary file, or from renaming it to `path`.
#[cfg(test)]
pub(crate) fn save(path: &Path, tree: &Tree, meta: &Meta) -> io::Result<()> {
    write(path, tree, meta)?.finish()
}

/// A snapshot written to its temporary file but not yet flushed to disk or renamed into place.
#[derive(Debug)]
pub(crate) struct Written {
    file: fs::File,
    temp: std::path::PathBuf,
    path: std::path::PathBuf,
}

impl Written {
    /// Flushes the file to disk (`FlushFileBuffers`, up to half a second for a big index), then renames it into
    /// place. It needs no tree. The engine calls it after releasing the tree lock, so a writer arriving
    /// meanwhile doesn't block every search behind it.
    ///
    /// # Errors
    ///
    /// Any error from syncing the file or renaming it into place.
    pub(crate) fn finish(self) -> io::Result<()> {
        self.file.sync_all()?;
        drop(self.file);
        fs::rename(&self.temp, &self.path)
    }
}

/// Writes the snapshot of `tree` to `path`'s temporary file. [`Written::finish`] completes [`save`].
///
/// # Errors
///
/// Any error from creating or writing the temporary file.
pub(crate) fn write(path: &Path, tree: &Tree, meta: &Meta) -> io::Result<Written> {
    let temp = path.with_extension("tmp");
    let mut file = io::BufWriter::with_capacity(1 << 20, fs::File::create(&temp)?);
    let mut sum = Checksum::default();
    let mut put = |file: &mut io::BufWriter<fs::File>, bytes: &[u8]| -> io::Result<()> {
        sum.update(bytes);
        file.write_all(bytes)
    };

    let mut header = Vec::with_capacity(HEADER);
    header.extend_from_slice(MAGIC);
    header.extend_from_slice(&FORMAT.to_le_bytes());
    header.extend_from_slice(&[0; 4]);
    for value in [meta.volume_serial, meta.journal_id, meta.next_usn.cast_unsigned()] {
        header.extend_from_slice(&value.to_le_bytes());
    }
    let names: usize = tree.names.segments().iter().map(|names| 4 + names.len()).sum();
    for len in [tree.recs.len(), tree.further.len(), names] {
        header.extend_from_slice(&(len as u64).to_le_bytes());
    }
    put(&mut file, &header)?;

    let mut buf = Vec::with_capacity(Rec::BYTES * 4096);
    for recs in tree.recs.chunks(4096) {
        buf.clear();
        buf.extend(recs.iter().flat_map(|rec| rec.to_bytes()));
        put(&mut file, &buf)?;
    }
    buf.clear();
    for further in &tree.further {
        for number in [further.rec, further.parent, further.name] {
            buf.extend_from_slice(&number.to_le_bytes());
        }
    }
    put(&mut file, &buf)?;
    for names in tree.names.segments() {
        put(&mut file, &num::index_u32(names.len()).to_le_bytes())?;
        put(&mut file, names)?;
    }
    file.write_all(&sum.finish().to_le_bytes())?;
    let file = file.into_inner().map_err(IntoInnerError::into_error)?;
    Ok(Written {
        file,
        temp,
        path: path.to_path_buf(),
    })
}

/// Why a snapshot can't be used.
#[derive(Debug, thiserror::Error)]
pub(crate) enum LoadError {
    /// The file can't be read.
    #[error("it can't be read: {0}")]
    Io(#[from] io::Error),
    /// The file isn't a snapshot of this format.
    #[error("it isn't of this format")]
    Format,
    /// The header's counts don't add up to the file's size.
    #[error("its size doesn't match its header")]
    Size,
    /// The stored checksum differs from the contents'.
    #[error("its checksum doesn't match")]
    Checksum,
    /// The contents can't be followed safely.
    #[error("its parts don't fit together")]
    Damaged,
}

/// Reads the snapshot saved at `path`.
///
/// # Errors
///
/// `Io` when the file can't be read, `Format` when it isn't a snapshot of this format, `Size` or `Checksum` when its
/// size or checksum doesn't match, and `Damaged` when what it says can't be followed.
pub(crate) fn load(path: &Path) -> Result<(Tree, Meta), LoadError> {
    let file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    // Decoded while reading, so the raw file and the index never occupy memory together.
    decode_from(io::BufReader::with_capacity(1 << 20, file), len)
}

/// A snapshot read from `bytes`.
///
/// # Errors
///
/// As `load`, but for `Io`.
#[cfg(any(test, fuzzing))]
pub(crate) fn decode(bytes: &[u8]) -> Result<(Tree, Meta), LoadError> {
    decode_from(bytes, bytes.len() as u64)
}

/// Reads a snapshot's sections in order, summing them for the checksum.
struct Input<R> {
    from: R,
    sum: Checksum,
}

impl<R: io::Read> Input<R> {
    /// Reads exactly `buf.len()` bytes, and sums them.
    ///
    /// # Errors
    ///
    /// When the input ends before `buf` is full, or can't be read.
    fn fill(&mut self, buf: &mut [u8]) -> io::Result<()> {
        self.from.read_exact(buf)?;
        self.sum.update(buf);
        Ok(())
    }

    /// `count` items, each made by `item` from its bytes.
    ///
    /// # Errors
    ///
    /// As `fill`.
    fn items<const SIZE: usize, T>(&mut self, count: usize, item: impl Fn([u8; SIZE]) -> T) -> io::Result<Vec<T>> {
        let mut items = Vec::with_capacity(count);
        let mut chunk = vec![[0u8; SIZE]; 4096];
        while items.len() < count {
            // Only the last chunk is shorter.
            chunk.truncate(count - items.len());
            self.fill(chunk.as_flattened_mut())?;
            items.extend(chunk.iter().map(|one| item(*one)));
        }
        Ok(items)
    }
}

// The readers below take a header that the caller has in full. A field past its end would be a bug in this file's layout,
// not damage in a snapshot.
const WITHIN: &str = "the field lies inside the header";

/// The 32-bit little-endian number in `bytes` at `at`.
///
/// # Panics
///
/// If `bytes` holds no number at `at`.
fn u32_in(bytes: &[u8], at: usize) -> u32 {
    le::u32_at(bytes, at).expect(WITHIN)
}

/// The 64-bit little-endian number in `bytes` at `at`.
///
/// # Panics
///
/// If `bytes` holds no number at `at`.
fn u64_in(bytes: &[u8], at: usize) -> u64 {
    le::u64_at(bytes, at).expect(WITHIN)
}

/// The decoded header of a snapshot.
struct Header {
    meta: Meta,
    recs: usize,
    further: usize,
    names: usize,
}

impl Header {
    /// Reads the header of a snapshot of `len` bytes, and checks that its counts add up to `len`.
    ///
    /// # Errors
    ///
    /// `Format` when `h` isn't a snapshot header of this format, and `Size` when its counts can't add up to `len`.
    fn parse(h: &[u8], len: u64) -> Result<Header, LoadError> {
        if !h.starts_with(MAGIC) || u32_in(h, 8) != FORMAT {
            return Err(LoadError::Format);
        }
        let meta = Meta {
            volume_serial: u64_in(h, 16),
            journal_id: u64_in(h, 24),
            next_usn: u64_in(h, 32).cast_signed(),
        };
        let count = |at| usize::try_from(u64_in(h, at)).map_err(|_| LoadError::Size);
        let (recs, further, names) = (count(40)?, count(48)?, count(56)?);
        let body = recs
            .checked_mul(Rec::BYTES)
            .and_then(|r| further.checked_mul(FURTHER)?.checked_add(r)?.checked_add(names));
        // So nothing below allocates more than the file can hold.
        if body.and_then(|b| b.checked_add(HEADER + 8)).map(|n| n as u64) != Some(len) {
            return Err(LoadError::Size);
        }
        Ok(Header {
            meta,
            recs,
            further,
            names,
        })
    }
}

/// A snapshot of `len` bytes from `from`.
///
/// # Errors
///
/// As `load`, but for what the reader raises: `Io` when `from` ends early or can't be read.
fn decode_from(from: impl io::Read, len: u64) -> Result<(Tree, Meta), LoadError> {
    let mut input = Input {
        from,
        sum: Checksum::default(),
    };
    if len < (HEADER + 8) as u64 {
        return Err(LoadError::Format);
    }
    let mut header = [0u8; HEADER];
    input.fill(&mut header)?;
    let Header {
        meta,
        recs,
        further,
        names,
    } = Header::parse(&header, len)?;

    let recs = input.items(recs, Rec::from_bytes)?;
    let further = input.items(further, |[a, b, c, d, e, f, g, h, i, j, k, l]: [u8; FURTHER]| Named {
        rec: u32::from_le_bytes([a, b, c, d]),
        parent: u32::from_le_bytes([e, f, g, h]),
        name: u32::from_le_bytes([i, j, k, l]),
    })?;
    let mut segments = Vec::new();
    let mut left = names;
    while left > 0 {
        let mut len = [0u8; 4];
        input.fill(&mut len)?;
        let len = u32::from_le_bytes(len) as usize;
        left = left.checked_sub(4 + len).ok_or(LoadError::Damaged)?;
        if len == 0 || len > SEGMENT {
            return Err(LoadError::Damaged);
        }
        let mut names = vec![0u8; len];
        input.fill(&mut names)?;
        segments.push(names);
    }
    let mut stored = [0u8; 8];
    input.from.read_exact(&mut stored)?;
    if input.sum.finish() != u64::from_le_bytes(stored) {
        return Err(LoadError::Checksum);
    }
    let tree = Tree::from_saved(recs, further, segments).ok_or(LoadError::Damaged)?;
    Ok((tree, meta))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::tests::found;
    use crate::tree::{ROOT, RecordState, make_ref};
    use crate::wtf8::Wtf8Buf;
    use std::path::PathBuf;

    fn sample() -> Tree {
        let mut tree = Tree::default();
        tree.set_record(
            ROOT,
            &RecordState {
                seq: 5,
                dir: true,
                ..Default::default()
            },
        );
        tree.set_record(
            20,
            &RecordState {
                seq: 1,
                dir: true,
                names: vec![(make_ref(ROOT, 5), "Üsers".into())],
                ..Default::default()
            },
        );
        tree.set_record(
            21,
            &RecordState {
                seq: 1,
                size: 42,
                modified: 9,
                names: vec![(make_ref(20, 1), "a.txt".into())],
                ..Default::default()
            },
        );
        tree.set_record(
            22,
            &RecordState {
                seq: 1,
                size: 8,
                names: vec![(make_ref(20, 1), "gone.txt".into())],
                ..Default::default()
            },
        );
        tree.remove_record(22);
        tree
    }

    fn sample_meta() -> Meta {
        Meta {
            volume_serial: 0xABCD,
            journal_id: 7,
            next_usn: 123_456,
        }
    }

    /// An empty folder for one test's snapshot.
    fn scratch_dir(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rsexplorer-index-snapshot-{}-{test}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The snapshot in `bytes` marked as of `format`, with its checksum put right.
    fn with_format(bytes: &[u8], format: u32) -> Vec<u8> {
        let mut bytes = bytes.to_vec();
        bytes[8..12].copy_from_slice(&format.to_le_bytes());
        let end = bytes.len() - 8;
        let mut sum = Checksum::default();
        sum.update(&bytes[..end]);
        let sum = sum.finish();
        bytes[end..].copy_from_slice(&sum.to_le_bytes());
        bytes
    }

    /// `rec` with one of its bytes changed.
    fn with(rec: Rec, at: usize, byte: u8) -> Rec {
        let mut bytes = rec.to_bytes();
        bytes[at] = byte;
        Rec::from_bytes(bytes)
    }

    #[test]
    fn round_trips() {
        let dir = scratch_dir("round-trips");
        let path = dir.join("C.idx");
        let meta = sample_meta();
        let mut tree = sample();
        // A file with two names.
        tree.set_record(
            24,
            &RecordState {
                seq: 1,
                size: 5,
                names: vec![
                    (make_ref(ROOT, 5), "one.lnk".into()),
                    (make_ref(ROOT, 5), "two.lnk".into()),
                ],
                ..Default::default()
            },
        );
        save(&path, &tree, &meta).unwrap();
        let (loaded, loaded_meta) = load(&path).unwrap();
        assert_eq!(loaded_meta, meta);
        assert_eq!(loaded.recs, tree.recs);
        assert_eq!(loaded.further, tree.further);
        assert_eq!(loaded.names, tree.names);
        let names = loaded.names_of(24).map(|named| loaded.names.get(named.name).bytes);
        assert_eq!(names.collect::<Vec<_>>(), [b"one.lnk", b"two.lnk"]);
        assert_eq!(loaded.stats().files, tree.stats().files);
        assert_eq!(found(&loaded, "txt"), [r"Üsers\a.txt"]);
        assert_eq!(found(&loaded, "üsers"), ["Üsers"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn damaged_snapshots_are_refused() {
        let dir = scratch_dir("damaged");
        let path = dir.join("C.idx");
        save(&path, &sample(), &sample_meta()).unwrap();
        let mut bytes = fs::read(&path).unwrap();
        bytes[HEADER + 3] ^= 1;
        assert!(matches!(decode(&bytes), Err(LoadError::Checksum)));
        assert!(decode(&bytes[..bytes.len() - 1]).is_err());
        assert!(decode(b"nothing").is_err());
        // One whose parts don't fit together is refused, though its checksum is right.
        let two = [
            (make_ref(ROOT, 5), "one.lnk".into()),
            (make_ref(20, 1), "two.lnk".into()),
        ];
        let linked = RecordState {
            seq: 1,
            names: two.into(),
            ..Default::default()
        };
        type Damage = fn(&mut Tree);
        let damages: [(&str, Damage); 8] = [
            ("a record in no use says something", |tree| {
                tree.recs[22] = with(tree.recs[22], 10, 9)
            }),
            ("a name between two names", |tree| {
                tree.recs[21] = with(tree.recs[21], 4, 1)
            }),
            ("a name past the last", |tree| tree.recs[21] = with(tree.recs[21], 6, 9)),
            ("the root has further names", |tree| {
                tree.recs[5] = with(tree.recs[5], 11, 0xFF)
            }),
            ("a file without the further names it has", |tree| tree.further.clear()),
            ("further names of a file that has none", |tree| {
                let first = *tree.further.first().unwrap();
                tree.further.insert(Named { rec: 21, ..first });
            }),
            ("further names of a record past the last", |tree| {
                let first = *tree.further.first().unwrap();
                tree.further.insert(Named { rec: 9999, ..first });
            }),
            ("a further name that is none", |tree| {
                let first = tree.further.pop_first().unwrap();
                tree.further.insert(Named {
                    name: first.name + 1,
                    ..first
                });
            }),
        ];
        for (what, damage) in damages {
            let mut tree = sample();
            tree.set_record(24, &linked);
            save(&path, &tree, &sample_meta()).unwrap();
            assert!(load(&path).is_ok());
            damage(&mut tree);
            save(&path, &tree, &sample_meta()).unwrap();
            assert!(matches!(load(&path), Err(LoadError::Damaged)), "{what}");
        }
        // So is one of another format, though everything in it adds up.
        save(&path, &sample(), &sample_meta()).unwrap();
        let bytes = with_format(&fs::read(&path).unwrap(), FORMAT + 1);
        assert!(matches!(decode(&bytes), Err(LoadError::Format)));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A name that isn't valid Unicode is saved with its unpaired surrogate and loads as it was, found by its text.
    #[test]
    fn a_name_that_isnt_valid_unicode_is_saved_as_it_is() {
        let dir = scratch_dir("wtf8");
        let path = dir.join("C.idx");
        let mut tree = sample();
        let name = Wtf8Buf::from_wide(&[u16::from(b'b'), 0xDC00, u16::from(b'.'), u16::from(b't')]);
        tree.set_record(
            23,
            &RecordState {
                seq: 1,
                size: 3,
                names: vec![(make_ref(20, 1), name.clone())],
                ..Default::default()
            },
        );
        save(&path, &tree, &sample_meta()).unwrap();
        let (loaded, _) = load(&path).unwrap();
        let named = loaded.names_of(23).next().unwrap();
        assert_eq!(loaded.names.get(named.name).bytes, name.as_bytes());
        assert_eq!(found(&loaded, "b"), ["Üsers\\b\u{FFFD}.t"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn checksum_doesnt_depend_on_how_bytes_arrive() {
        let data: Vec<u8> = (0..1000u32).map(|i| (i * 7).to_le_bytes()[0]).collect();
        let mut whole = Checksum::default();
        whole.update(&data);
        let mut pieces = Checksum::default();
        for piece in data.chunks(13) {
            pieces.update(piece);
        }
        assert_eq!(whole.finish(), pieces.finish());
    }
}
