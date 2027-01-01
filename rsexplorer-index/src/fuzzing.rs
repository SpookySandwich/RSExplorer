//! What the fuzz targets in `fuzz/` run (README.md says how). Each entry takes any bytes at all, as a damaged or
//! hostile volume, file or client could hold them, and must come back: a panic, a wait without end or memory without
//! bound is a bug in what it calls.
//!
//! The crate's own tests build this module too and run every entry over the seeds the targets start from. An
//! input that once failed is kept under tests/data/fuzz, with a test of its own next to the parser it broke.

#![forbid(unsafe_code)]

use crate::engine::Engine;
use crate::proto::{self, Place, Request, SearchRequest};
use crate::query::Matcher;
use crate::record::{self, AttributeList, Parsed};
use crate::snapshot::{self, Checksum};
use crate::tree::{Builder, FIRST_USER_RECORD, IdMap, Paths, ROOT, RecordState, Search, Tree, make_ref};
use crate::wanted::Test;
use crate::{num, usn, volume, wtf8};

/// One file record of the $MFT: fixups, header, attributes, names and sizes, both the way a scan reads it
/// (a torn record fails) and the way a record from the file system is read; then its attribute list and where
/// its data runs put it on the disk.
///
/// # Panics
///
/// If a record that parses breaks what the parsers promise: a free record that names or sizes anything, say.
pub fn mft_record(data: &[u8]) {
    for strict in [true, false] {
        let mut record = data.to_vec();
        let Some(parsed) = record::parse(&mut record, strict) else {
            continue;
        };
        if !parsed.in_use {
            assert!(
                parsed.names.is_empty() && parsed.size.is_none(),
                "a free record says nothing"
            );
        }
        for name in &parsed.names {
            let units = wtf8::to_wide(name.name.as_bytes()).expect("a name is WTF-8");
            assert!(units.len() <= 255, "an NTFS name is 255 UTF-16 units at most");
        }
        if let Some(AttributeList::Resident(list)) = &parsed.attribute_list {
            let _ = record::extension_records(list, parsed.base);
        }
        // `record` has its fixups applied now, as the $MFT's own record has when its extents are read.
        let extents = record::data_extents(&record);
        let _ = volume::extends_mft(&record);
        for cluster in [512, 4096, 2 << 20] {
            for (at, disk, len) in volume::byte_extents(cluster, &extents) {
                assert!(
                    at.checked_add(len).is_some() && disk.checked_add(len).is_some(),
                    "an extent ends inside what a u64 can say"
                );
            }
        }
    }
}

/// The size of a record in [`mft_scan`]'s input, the usual one on a drive.
const SCAN_RECORD: usize = 1024;

/// The record number [`mft_scan`] gives its `i`th record: the root first, then the first records that are files'.
fn scan_number(i: usize) -> u32 {
    if i == 0 {
        ROOT
    } else {
        FIRST_USER_RECORD + num::index_u32(i) - 1
    }
}

/// A stretch of the $MFT, one record after another, read into an index the way a scan does; then the same
/// records again as the changes a journal brings, last first, so every name goes and comes back.
pub fn mft_scan(data: &[u8]) {
    let count = data.len() / SCAN_RECORD;
    let mut builder = Builder::new(scan_number(count) as usize + 1);
    let mut read: Vec<(u32, Parsed)> = Vec::new();
    for (i, chunk) in data.as_chunks::<SCAN_RECORD>().0.iter().enumerate() {
        let mut record = chunk.to_vec();
        if let Some(parsed) = record::parse(&mut record, true) {
            read.push((scan_number(i), parsed.clone()));
            volume::merge(&mut builder, u64::from(scan_number(i)), parsed);
        }
    }
    let mut tree = builder.finish();
    walk(&tree);
    for (number, parsed) in read.into_iter().rev() {
        if parsed.in_use && parsed.base == 0 {
            tree.set_record(number, &state_of(parsed));
        } else {
            tree.remove_record(number);
        }
    }
    walk(&tree);
    tree.compact();
    walk(&tree);
}

/// What a parsed base record says, as the index takes a change.
fn state_of(parsed: Parsed) -> RecordState {
    RecordState {
        seq: parsed.seq,
        dir: parsed.dir,
        modified: parsed.modified.unwrap_or(0),
        size: parsed.size.unwrap_or(0),
        names: parsed.names.into_iter().map(|n| (n.parent, n.name)).collect(),
        ..RecordState::default()
    }
}

/// What a search asks of an index, over every name it holds.
fn walk(tree: &Tree) {
    let mut paths = Paths::new(tree, ROOT);
    for n in 0..num::index_u32(tree.recs.len()) {
        for named in tree.names_of(n) {
            let _ = paths.of(named);
        }
    }
    let _ = tree.stats();
    for test in [Test::anything(), Test::Word("a".into())] {
        let matcher = Matcher::new(&test).expect("a small test");
        for scope in [ROOT, FIRST_USER_RECORD] {
            let search = Search {
                matcher: &matcher,
                scope,
                deep: true,
            };
            let mut paths = Paths::new(tree, scope);
            for named in tree.search(&search, 0, usize::MAX, &|| false).names {
                assert!(paths.of(named).is_some(), "what is found has a path");
            }
        }
    }
}

/// The parts of the NTFS format that are read on their own: a run list, a $`FILE_NAME` value and an attribute list.
///
/// # Panics
///
/// If a part that reads breaks what the format allows: a run with no clusters, or a name past 255 units.
pub fn ntfs_parts(data: &[u8]) {
    if let Ok(runs) = record::parse_runs(data) {
        assert!(
            runs.iter().all(|run| run.clusters > 0),
            "a run that is read has clusters"
        );
    }
    if let Some(name) = record::file_name(data) {
        let units = wtf8::to_wide(name.name.as_bytes()).expect("a name is WTF-8");
        assert!(units.len() <= 255, "an NTFS name is 255 UTF-16 units at most");
    }
    let _ = record::extension_records(data, 0);
}

/// A page of the change journal: its records, and the records they touched.
pub fn usn_page(data: &[u8]) {
    let Some((_, records, _)) = usn::parse_page(data) else {
        return;
    };
    let [all, recent] = [None, records.first().map(|r| r.time)].map(|since| {
        let mut touched = IdMap::default();
        usn::touch(&mut touched, &mut IdMap::default(), &records, since);
        touched
    });
    assert!(all.values().all(|reread| *reread) && recent.len() <= all.len());
}

/// `bytes` with the checksum of everything before its last eight bytes written into them: what a damaged file
/// would have to hold to get past the checksum.
fn with_checksum(bytes: &[u8]) -> Option<Vec<u8>> {
    let (body, _) = bytes.split_last_chunk::<8>()?;
    let mut sum = Checksum::default();
    sum.update(body);
    Some([body, &sum.finish().to_le_bytes()].concat())
}

/// A saved index: first as it is (nearly every change fails its size or its checksum), then with its checksum
/// put right, so what the loader checks behind it is reached, and an index that loads is searched and changed.
pub fn snapshot(data: &[u8]) {
    let _ = snapshot::decode(data);
    let Some(fixed) = with_checksum(data) else {
        return;
    };
    let Ok((mut tree, _)) = snapshot::decode(&fixed) else {
        return;
    };
    walk(&tree);
    for n in (0..num::index_u32(tree.recs.len())).step_by(2) {
        tree.remove_record(n);
    }
    walk(&tree);
    tree.compact();
    walk(&tree);
}

/// A drive with a few files: names with spaces, cases, accents, other scripts and an emoji, sizes from none to past
/// 4 GiB, a hidden system file, and a file with two names. Its folder `Users\me` is record 21.
fn small_drive() -> Tree {
    let mut tree = Tree::default();
    let state = |dir: bool, size: u64, names: &[(u32, &str)]| RecordState {
        seq: 1,
        dir,
        modified: 134_116_992_000_000_000,
        size,
        names: names
            .iter()
            .map(|&(parent, name)| {
                let seq = if parent == ROOT { 5 } else { 1 };
                (make_ref(parent, seq), name.into())
            })
            .collect(),
        ..RecordState::default()
    };
    tree.set_record(
        ROOT,
        &RecordState {
            seq: 5,
            ..state(true, 0, &[])
        },
    );
    for (n, dir, size, names) in [
        (20, true, 0, &[(ROOT, "Users")][..]),
        (21, true, 0, &[(20, "me")]),
        (40, false, 48_000, &[(21, "report 2024.docx")]),
        (41, false, 3_200_000, &[(21, "Photo.JPG"), (20, "same photo.jpg")]),
        (42, false, 0, &[(21, "notes.txt")]),
        (43, false, 282, &[(21, "desktop.ini")]),
        (44, false, 10 << 30, &[(21, "Ünïcode ñame.tar.zst")]),
        (45, true, 0, &[(21, "报告 レポート")]),
        (46, false, 1_024, &[(45, "🙂.rs")]),
    ] {
        tree.set_record(n, &state(dir, size, names));
    }
    tree
}

/// What the volume of [`small_drive`] calls itself.
const SERIAL: u32 = 0xABCD_1234;

/// A request as the pipe carries it, its length and JSON, read and answered as the service does.
///
/// # Panics
///
/// If the answer isn't one that the program can read to its end.
pub fn pipe_request(data: &[u8]) {
    let Ok(request) = proto::read_request(&mut &data[..]) else {
        return;
    };
    answered(&request);
}

/// A search for whatever the text says, a condition on each line: a line that starts with `*` or `?` or holds one is a
/// pattern, one that starts with `.` an extension, and any other a word.
///
/// # Panics
///
/// As [`pipe_request`].
pub fn query(data: &[u8]) {
    let text = String::from_utf8_lossy(data);
    let test = text
        .lines()
        .take(8)
        .flat_map(|line| {
            [
                if line.contains(['*', '?']) {
                    Test::Like(line.into())
                } else if let Some(extension) = line.strip_prefix('.') {
                    Test::Extension(vec![extension.into()])
                } else {
                    Test::Word(line.into())
                },
                Test::Text(line.into()),
            ]
        })
        .collect();
    answered(&Request::Search(SearchRequest {
        folder: Place {
            drive: 'T',
            serial: SERIAL,
            folder: make_ref(ROOT, 5),
        },
        deep: true,
        test: Test::Any(test),
    }));
}

/// Answers `request` over [`small_drive`] and reads the answer back.
fn answered(request: &Request) {
    let engine = Engine::with_trees([('T', SERIAL, small_drive())]);
    let mut wire = Vec::new();
    match request {
        Request::Status => {
            let message = proto::Message::Status(engine.status());
            proto::write_message(&mut wire, &message).expect("memory takes anything");
        }
        Request::Search(search) => engine
            .search(search, &mut wire, &|| false)
            .expect("memory takes anything"),
        // It takes an account, which the pipe asks Windows for.
        Request::Switch(_) => return,
    }
    let mut wire = &wire[..];
    let mut last = None;
    while let Some((kind, payload)) = proto::read_frame(&mut wire).expect("whole frames") {
        if kind == proto::FRAME_HITS {
            assert!(proto::decode_hits(&payload).is_some_and(|hits| !hits.is_empty()));
        } else {
            last = serde_json::from_slice::<proto::Message>(&payload).ok();
        }
    }
    assert!(last.is_some(), "every answer ends with a message");
}

#[cfg(test)]
mod tests;
