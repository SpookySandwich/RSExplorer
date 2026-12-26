use super::*;
use crate::query::tests::random;
use crate::record::tests::RecordBuilder;
use std::path::{Path, PathBuf};

/// A target's name, the entry it runs and the inputs it starts from.
type Target = (&'static str, fn(&[u8]), Vec<Vec<u8>>);

const IN_USE: u16 = 1;
const DIRECTORY: u16 = 2;
const WIN32: u8 = 1;
const ROOT_REF: u64 = 0x5 | (5 << 48);

/// A reference to [`mft_scan`]'s `i`th record, sequence 1.
fn scanned(i: usize) -> u64 {
    make_ref(scan_number(i), 1)
}

fn records() -> Vec<Vec<u8>> {
    let runs = [0x21, 0x10, 0x00, 0x01, 0x11, 0x20, 0x80, 0x01, 0x05, 0x00];
    vec![
        RecordBuilder::new(1024, 7, IN_USE, 0)
            .std_info(133_000_000_000_000_000, 0x20)
            .file_name(ROOT_REF, WIN32, "Long file name.txt")
            .file_name(ROOT_REF, 2, "LONGFI~1.TXT")
            .file_name(scanned(1), 0, "a much longer hard link name.txt")
            .data(b"hello")
            .build(),
        RecordBuilder::new(1024, 1, IN_USE | DIRECTORY, 0)
            .std_info(1, 0x10)
            .file_name(ROOT_REF, 3, "Üsers")
            .build(),
        RecordBuilder::new(1024, 1, IN_USE, 0)
            .std_info(1, 0x20)
            .file_name(scanned(1), WIN32, "big.iso")
            .data_runs("Zone.Identifier", 0, 99, &runs)
            .data_runs("", 0, 4_700_000_000, &runs)
            .build(),
        RecordBuilder::new(1024, 1, IN_USE, 0)
            .std_info(1, 0)
            .file_name(scanned(1), WIN32, "listed.bin")
            .attribute_list(&[(0x10, 50), (0x30, 0x3d | (1 << 48)), (0x80, 62), (0x30, 50)])
            .build(),
        // An extension record: a name and a later extent of record 2's.
        RecordBuilder::new(1024, 3, IN_USE, scanned(2))
            .file_name(ROOT_REF, WIN32, "second name.iso")
            .data_runs("", 16, 0, &runs)
            .build(),
        RecordBuilder::new(1024, 9, 0, 0)
            .file_name(ROOT_REF, WIN32, "deleted.txt")
            .build(),
        RecordBuilder::new(4096, 2, IN_USE | DIRECTORY, 0)
            .file_name(ROOT_REF, WIN32, "a folder in a 4 KB record")
            .build(),
    ]
}

fn scans() -> Vec<Vec<u8>> {
    let root = RecordBuilder::new(1024, 5, IN_USE | DIRECTORY, 0)
        .file_name(ROOT_REF, 3, ".")
        .build();
    let all: Vec<Vec<u8>> = records().into_iter().filter(|r| r.len() == SCAN_RECORD).collect();
    let whole = [vec![root.clone()], all.clone()].concat().concat();
    // Two folders, each in the other, and a file in one of them.
    let knot = [
        root,
        RecordBuilder::new(1024, 1, IN_USE | DIRECTORY, 0)
            .file_name(scanned(2), WIN32, "a")
            .build(),
        RecordBuilder::new(1024, 1, IN_USE | DIRECTORY, 0)
            .file_name(scanned(1), WIN32, "b")
            .build(),
        RecordBuilder::new(1024, 1, IN_USE, 0)
            .file_name(scanned(1), WIN32, "in a knot.txt")
            .data(b"12345")
            .build(),
    ]
    .concat();
    vec![whole, knot, all[..2].concat()]
}

fn parts() -> Vec<Vec<u8>> {
    let mut name = vec![0u8; 0x42];
    name[0..8].copy_from_slice(&ROOT_REF.to_le_bytes());
    name[0x40] = 5;
    name[0x41] = WIN32;
    name.extend("né.txt".encode_utf16().take(5).flat_map(u16::to_le_bytes));
    let mut list = Vec::new();
    for (kind, reference) in [(0x30u32, 0x3du64 | (1 << 48)), (0x80, 62), (0x10, 50)] {
        let mut entry = [0u8; 0x20];
        entry[0..4].copy_from_slice(&kind.to_le_bytes());
        entry[4..6].copy_from_slice(&0x20u16.to_le_bytes());
        entry[0x10..0x18].copy_from_slice(&reference.to_le_bytes());
        list.extend(entry);
    }
    vec![
        vec![
            0x21, 0x10, 0x00, 0x01, 0x11, 0x20, 0x80, 0x01, 0x05, 0x11, 0x01, 0x10, 0x00,
        ],
        vec![0x48, 0xFF, 0xFF, 0xFF, 0x7F, 1, 2, 3, 4, 5, 6, 7, 8, 0x00],
        name,
        list,
    ]
}

fn journal_pages() -> Vec<Vec<u8>> {
    use crate::usn::tests::record;
    let file = |n: u32| make_ref(n, 1);
    let closed = |reason: u32| reason | usn::REASON_CLOSE;
    let mut page = 9000i64.to_le_bytes().to_vec();
    for r in [
        record(100, file(200), file(21), usn::REASON_FILE_CREATE, "new folder"),
        record(110, file(201), file(200), closed(usn::REASON_FILE_CREATE), "notes.txt"),
        record(120, file(201), file(200), usn::REASON_RENAME_OLD_NAME, "notes.txt"),
        record(
            130,
            file(201),
            file(21),
            closed(usn::REASON_RENAME_NEW_NAME),
            "moved.txt",
        ),
        record(170, file(200), file(21), closed(usn::REASON_FILE_DELETE), "new folder"),
    ] {
        page.extend(r);
    }
    let mut short = 1i64.to_le_bytes().to_vec();
    short.extend(record(
        1,
        file(40),
        ROOT_REF,
        closed(usn::REASON_FILE_DELETE),
        "été.txt",
    ));
    short.extend([0u8; 4]);
    vec![page, short]
}

fn snapshots() -> Vec<Vec<u8>> {
    // A folder of its own each time: tests run side by side.
    static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("rsexplorer-fuzz-seeds-{}-{call}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("C.idx");
    let mut tree = small_drive();
    tree.remove_record(42);
    // A name that isn't valid Unicode, kept with its unpaired surrogate.
    tree.set_record(
        47,
        &RecordState {
            seq: 1,
            size: 1,
            names: vec![(make_ref(21, 1), wtf8::Wtf8Buf::from_wide(&[u16::from(b'x'), 0xD800]))],
            ..Default::default()
        },
    );
    let meta = snapshot::Meta {
        volume_serial: 0xABCD,
        journal_id: 7,
        next_usn: 123_456,
    };
    let seeds = [tree, Tree::default()].map(|tree| {
        snapshot::save(&path, &tree, &meta).unwrap();
        std::fs::read(&path).unwrap()
    });
    std::fs::remove_dir_all(&dir).unwrap();
    seeds.into()
}

fn queries() -> Vec<Vec<u8>> {
    [
        "notes",
        "report 2024",
        "*.docx",
        ".jpg",
        "Ü*",
        "報告",
        "れぽーと",
        "*",
        "",
        "a?b*c",
        "notes\n*.tmp\n.rs",
    ]
    .map(|query| query.as_bytes().to_vec())
    .into()
}

/// Requests of both kinds the pipe carries, written as the client writes them.
fn requests() -> Vec<Vec<u8>> {
    let search = |folder: u64, test: Test| {
        Request::Search(SearchRequest {
            folder: Place {
                drive: 'T',
                serial: SERIAL,
                folder,
            },
            deep: folder % 2 == 1,
            test,
        })
    };
    [
        Request::Status,
        search(ROOT_REF, Test::anything()),
        search(
            make_ref(21, 1),
            Test::All(vec![
                Test::Any(vec![Test::Word("report".into()), Test::Text("été".into())]),
                Test::Like("*.*x".into()),
                Test::Extension(vec!["docx".into()]),
                Test::File,
                Test::Size(1, 1 << 40),
                Test::Modified(0, i64::MAX),
            ]),
        ),
        search(make_ref(20, 1), Test::Folder),
    ]
    .iter()
    .map(|request| {
        let mut bytes = Vec::new();
        proto::write_request(&mut bytes, request).unwrap();
        bytes
    })
    .collect()
}

fn targets() -> Vec<Target> {
    vec![
        ("mft_record", mft_record, records()),
        ("mft_scan", mft_scan, scans()),
        ("ntfs_parts", ntfs_parts, parts()),
        ("usn_page", usn_page, journal_pages()),
        ("snapshot", snapshot, snapshots()),
        ("query", query, queries()),
        ("pipe_request", pipe_request, requests()),
    ]
}

fn fuzz_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fuzz")
}

#[test]
fn every_entry_takes_its_seeds() {
    for (name, entry, seeds) in targets() {
        assert!(!seeds.is_empty(), "{name} has seeds");
        for seed in &seeds {
            entry(seed);
            // And the starts of each, as a read cut short would leave them.
            for cut in (0..seed.len()).step_by(seed.len() / 64 + 1) {
                entry(&seed[..cut]);
            }
        }
    }
}

/// The inputs that once failed in a fuzzing session, over every entry.
#[test]
fn every_entry_takes_what_once_failed() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/fuzz");
    let inputs: Vec<Vec<u8>> = std::fs::read_dir(data)
        .unwrap()
        .map(|file| file.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "bin"))
        .map(|path| std::fs::read(path).unwrap())
        .collect();
    assert_eq!(inputs.len(), 4);
    for (_, entry, _) in targets() {
        inputs.iter().for_each(|input| entry(input));
    }
}

/// `seed` with a few of its bytes changed, moved, cut or repeated: what a fuzzer does, without its eye for new paths.
fn mutated(seed: &[u8], next: &mut impl FnMut(usize) -> usize) -> Vec<u8> {
    let mut bytes = seed.to_vec();
    for _ in 0..=next(6) {
        if bytes.is_empty() {
            bytes.push(0);
        }
        let at = next(bytes.len());
        match next(6) {
            0 => bytes[at] ^= 1 << next(8),
            1 => bytes[at] = [0, 1, 0x7F, 0x80, 0xFF][next(5)],
            2 => {
                // A length, a count or an offset, at one of its ends.
                let value = [0u32, 1, 7, 8, 0x7FFF_FFFF, 0x8000_0000, u32::MAX][next(7)].to_le_bytes();
                let end = (at + 4).min(bytes.len());
                bytes[at..end].copy_from_slice(&value[..end - at]);
            }
            3 => bytes.truncate(at),
            4 => {
                let piece = bytes[at..(at + 1 + next(64)).min(bytes.len())].to_vec();
                let to = next(bytes.len());
                bytes.splice(to..to, piece);
            }
            _ => {
                let end = (at + 1 + next(16)).min(bytes.len());
                bytes.drain(at..end);
            }
        }
    }
    bytes
}

/// Runs each entry over so many damaged seeds, or only the one that `RSEXPLORER_FUZZ` names. An entry gets the same
/// inputs either way.
fn run_mutations(rounds: usize) {
    let only = std::env::var("RSEXPLORER_FUZZ").ok();
    let mut next = random();
    for (name, entry, seeds) in targets() {
        let runs = only.as_deref().is_none_or(|only| only == name);
        for round in 0..rounds {
            let input = mutated(&seeds[next(seeds.len())], &mut next);
            if runs {
                let ran = std::panic::catch_unwind(|| entry(&input));
                assert!(ran.is_ok(), "{name}, round {round}: {input:02X?}");
            }
        }
    }
}
/// Damaged inputs by the thousand, the same on each run. libFuzzer needs a nightly compiler, this doesn't.
#[test]
fn every_entry_takes_damaged_seeds() {
    run_mutations(3_000);
}

/// The same for a long while, on two cores:
/// `$env:RAYON_NUM_THREADS = 2; cargo test --release --lib damaged_seeds_for_long -- --ignored`.
#[test]
#[ignore = "takes minutes"]
fn every_entry_takes_damaged_seeds_for_long() {
    run_mutations(1_000_000);
}

#[test]
fn the_seeds_say_what_they_are_meant_to() {
    // A seed that no longer parses would leave its target fuzzing nothing but the first check.
    for mut record in records() {
        assert!(record::parse(&mut record, true).is_some());
    }
    for page in journal_pages() {
        assert!(usn::parse_page(&page).is_some_and(|(_, records, lost)| !records.is_empty() && lost == 0));
    }
    for bytes in snapshots() {
        assert!(snapshot::decode(&bytes).is_ok());
    }
    for bytes in requests() {
        assert!(proto::read_request(&mut bytes.as_slice()).is_ok());
    }
    assert!(record::parse_runs(&parts()[0]).is_ok());
    assert!(record::file_name(&parts()[2]).is_some());
    let scan = &scans()[0];
    let records = scan.as_chunks::<SCAN_RECORD>().0;
    let parsed = records
        .iter()
        .filter(|r| record::parse(&mut r.to_vec(), true).is_some());
    assert_eq!(parsed.count(), scan.len() / SCAN_RECORD);
    assert_eq!(scan_number(1), FIRST_USER_RECORD);
}

/// Writes each target's seeds where `cargo fuzz run <target>` looks first, `fuzz/corpus/<target>`:
/// `cargo test --lib fuzzing::tests::write_the_seeds -- --ignored`.
#[test]
#[ignore = "writes the fuzz targets' seeds, for a fuzzing session"]
fn write_the_seeds() {
    for (name, _, seeds) in targets() {
        let dir = fuzz_dir().join("corpus").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        for (i, seed) in seeds.iter().enumerate() {
            std::fs::write(dir.join(format!("seed-{i:02}")), seed).unwrap();
        }
    }
}

#[test]
fn every_entry_has_its_target_and_every_target_its_entry() {
    let manifest = std::fs::read_to_string(fuzz_dir().join("Cargo.toml")).unwrap();
    let mut named: Vec<&str> = manifest
        .lines()
        .filter_map(|line| line.strip_prefix("name = \"")?.strip_suffix('"'))
        .filter(|name| *name != "rsexplorer-index-fuzz")
        .collect();
    named.sort_unstable();
    let mut entries: Vec<&str> = targets().iter().map(|target| target.0).collect();
    entries.sort_unstable();
    assert_eq!(named, entries);
    for name in entries {
        let target = std::fs::read_to_string(fuzz_dir().join("fuzz_targets").join(format!("{name}.rs"))).unwrap();
        assert!(
            target.contains(&format!("target!({name})")),
            "{name}.rs runs fuzzing::{name}"
        );
    }
}
