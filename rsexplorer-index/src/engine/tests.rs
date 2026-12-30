//! Tests of the engine: what it answers, and when it says that it can't.

use super::follow::Restart;
use super::stop::{Woken, poke_bit, question_bit};
use super::watch::{Idle, JournalWait, Watch};
use super::*;
use crate::proto::{self, FRAME_HITS, MAX_FRAME, Place, SearchRequest};
use crate::tree::tests::{dir, file, sample};
use crate::tree::{ROOT, make_ref};
use crate::wanted::Test;
use std::io::{self, Write};

mod watch;

/// What the volumes in these tests call themselves.
pub(super) const SERIAL: u32 = 0xABCD_1234;

pub(super) fn in_folder(folder: u32, seq: u16, test: Test) -> SearchRequest {
    SearchRequest {
        folder: Place {
            drive: 'T',
            serial: SERIAL,
            folder: make_ref(folder, seq),
        },
        deep: true,
        test,
    }
}

/// The paths that an answer names, sorted, and its last message.
pub(super) fn read_answer(mut wire: &[u8]) -> (Vec<String>, Message) {
    let mut paths = Vec::new();
    while let Some((kind, payload)) = proto::read_frame(&mut wire).unwrap() {
        assert!(payload.len() < MAX_FRAME);
        if kind == FRAME_HITS {
            let hits = proto::decode_hits(&payload).unwrap();
            paths.extend(hits.iter().map(|hit| hit.path.to_str().unwrap().to_owned()));
        } else {
            assert!(wire.is_empty(), "a message ends the answer");
            paths.sort();
            return (paths, serde_json::from_slice(&payload).unwrap());
        }
    }
    panic!("the answer has no end");
}

pub(super) fn ask(engine: &Engine, request: &SearchRequest) -> (Vec<String>, Message) {
    let mut wire = Vec::new();
    engine.search(request, &mut wire, &|| false).unwrap();
    read_answer(&wire)
}

fn elsewhere(engine: &Engine, request: &SearchRequest) -> String {
    match ask(engine, request) {
        (paths, Message::Elsewhere(why)) if paths.is_empty() => why,
        other => panic!("{other:?}"),
    }
}

#[test]
fn answers_with_everything_below_the_folder_and_no_match_is_an_answer_too() {
    let engine = Engine::with_trees([('T', SERIAL, sample())]);
    let (paths, last) = ask(&engine, &in_folder(21, 1, Test::Like("*.pdf".into())));
    assert_eq!(paths, [r"docs\.hidden\c.pdf", r"docs\b.pdf"]);
    assert_eq!(last, Message::Done { count: 2 });
    let nothing = ask(&engine, &in_folder(ROOT, 5, Test::Word("nothing like it".into())));
    assert_eq!(nothing, (vec![], Message::Done { count: 0 }));
    let status = engine.status();
    assert_eq!((status.drives[0].files, status.drives[0].folders), (4, 5));
}

/// Each of these must send the program to the folders. "Nothing found" would be wrong.
#[test]
fn says_so_when_it_cannot_know() {
    let engine = Engine::with_trees([('T', SERIAL, sample())]);
    let request = in_folder(21, 1, Test::anything());
    let other = |change: fn(&mut Place)| {
        let mut request = request.clone();
        change(&mut request.folder);
        request
    };
    assert!(elsewhere(&engine, &other(|place| place.drive = 'X')).contains("isn't indexed"));
    assert!(elsewhere(&engine, &other(|place| place.serial += 1)).contains("another drive"));
    // Another folder took the record, the record is a file's, or there is none.
    for folder in [make_ref(21, 2), make_ref(22, 1), make_ref(9_999, 1), u64::MAX] {
        let mut request = request.clone();
        request.folder.folder = folder;
        assert!(elsewhere(&engine, &request).contains("isn't in the index"));
    }
    let much = in_folder(21, 1, Test::Any(vec![Test::File; 10_000]));
    assert!(elsewhere(&engine, &much).contains("too much"));

    let slot = engine.slot('T').unwrap();
    slot.caught_up(0, 3);
    assert!(elsewhere(&engine, &request).contains("couldn't be read"));
    slot.caught_up(0, 0);
    slot.following().answered = 0;
    engine.stop.set();
    assert!(elsewhere(&engine, &request).contains("behind"));
    slot.stop_answering();
    slot.status().state = DriveState::Failed;
    assert!(elsewhere(&engine, &request).contains("failed"));
    // A drive that is being read is worth waiting for.
    *slot.status() = DriveStatus {
        done: 3,
        total: 9,
        ..Default::default()
    };
    assert_eq!(ask(&engine, &request), (vec![], Message::Reading { done: 3, total: 9 }));
}

/// Collects an answer, and does something to the drive before each write.
struct Meanwhile<F> {
    wire: Vec<u8>,
    act: F,
}

impl<F: FnMut()> Write for Meanwhile<F> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (self.act)();
        self.wire.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A drive with a file for each of these numbers in the folder 100.
fn many(numbers: std::ops::Range<u32>) -> Tree {
    let mut tree = sample();
    tree.set_record(100, &dir(1, &[(ROOT, "many")]));
    for n in numbers {
        tree.set_record(n, &file(1, &[(100, &format!("file {n}.txt"))]));
    }
    tree
}

/// An answer larger than one part is sent without holding the drive, and what happens to other files meanwhile
/// neither loses a name nor sends one twice.
#[test]
fn a_large_answer_has_each_name_once_while_the_drive_changes() {
    let engine = Engine::with_trees([('T', SERIAL, many(1_000..401_000))]);
    let slot = engine.slot('T').unwrap();
    let mut n = 1_000;
    let mut out = Meanwhile {
        wire: Vec::new(),
        act: || {
            let mut tree = slot
                .tree
                .try_write()
                .expect("nothing holds the index while a client reads");
            // Files come, change and go: the first hundreds are deleted, and new names take their places.
            n += 1;
            tree.remove_record(n);
            tree.set_record(500_000 + n, &file(1, &[(100, &format!("new {n}.txt"))]));
            tree.set_record(400_000, &file(u64::from(n), &[(100, "file 400000.txt")]));
            if n % 8 == 0 {
                tree.compact();
            }
        },
    };
    let request = in_folder(100, 1, Test::Like("file *.txt".into()));
    engine.search(&request, &mut out, &|| false).unwrap();
    let (paths, last) = read_answer(&out.wire);
    assert!(n < 2_000 && n > 1_003, "{n} writes");
    assert_eq!(
        last,
        Message::Done {
            count: paths.len() as u64
        }
    );
    let stayed: Vec<String> = (2_000..401_000).map(|n| format!("file {n}.txt")).collect();
    let mut once = paths.clone();
    once.dedup();
    assert_eq!(once.len(), paths.len(), "none twice");
    assert!(
        stayed.iter().all(|path| paths.binary_search(path).is_ok()),
        "none missing"
    );
}

#[test]
fn an_answer_begun_on_an_index_that_is_replaced_is_no_answer() {
    let engine = Engine::with_trees([('T', SERIAL, many(1_000..401_000))]);
    let slot = engine.slot('T').unwrap();
    let mut out = Meanwhile {
        wire: Vec::new(),
        act: || slot.start_answering(SERIAL),
    };
    engine
        .search(&in_folder(100, 1, Test::anything()), &mut out, &|| false)
        .unwrap();
    let (paths, last) = read_answer(&out.wire);
    assert!(!paths.is_empty() && paths.len() < 400_000);
    assert!(matches!(last, Message::Elsewhere(_)), "{last:?}");
}

#[test]
fn a_client_that_has_gone_ends_the_search() {
    let engine = Engine::with_trees([('T', SERIAL, sample())]);
    let mut wire = Vec::new();
    let ended = engine.search(&in_folder(ROOT, 5, Test::anything()), &mut wire, &|| true);
    assert_eq!(ended.unwrap_err().raw_os_error(), Some(ERROR_BROKEN_PIPE));
    assert!(wire.is_empty());
}

#[test]
fn after_a_panic_the_snapshot_is_tried_and_then_the_whole_drive() {
    let engine = Engine::with_trees([('T', SERIAL, sample())]);
    let slot = engine.slot('T').unwrap();
    let seen = Mutex::new(Vec::new());
    engine.keep_following(&slot, Duration::ZERO, |rescan| {
        // Nothing after the second call may panic here, or this would never return.
        let mut tree = slot.tree.write().unwrap_or_else(PoisonError::into_inner);
        let mut seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
        seen.push((rescan, slot.following().serial.is_some(), tree.stats().files));
        if seen.len() <= 2 {
            tree.recs.clear();
            panic!("on purpose, with the index half changed");
        }
        Ok(())
    });
    let seen = seen.into_inner().unwrap_or_else(PoisonError::into_inner);
    assert_eq!(seen, [(false, true, 4), (false, false, 0), (true, false, 0)]);
    // Other work that panics is caught too.
    assert_eq!(engine.log.catch("a test", || 5), Some(5));
    assert_eq!(engine.log.catch("a test", || -> u32 { panic!("on purpose") }), None);
}

/// Whatever ends the following of a drive ends the answers too, before the reason is even looked at.
#[test]
fn a_drive_that_is_no_longer_followed_no_longer_answers() {
    for (restart, reading) in [
        (Restart::Rescan("lost".into()), true),
        (Restart::Broken("lost".into()), false),
    ] {
        let engine = Engine::with_trees([('T', SERIAL, sample())]);
        let slot = engine.slot('T').unwrap();
        let restart = Mutex::new(Some(restart));
        let heard = Mutex::new(None);
        engine.keep_following(&slot, Duration::ZERO, |_| {
            let Some(why) = restart.lock().unwrap().take() else {
                *heard.lock().unwrap() = Some(ask(&engine, &in_folder(21, 1, Test::anything())));
                return Ok(());
            };
            Err(why)
        });
        let (paths, last) = heard.into_inner().unwrap().unwrap();
        assert!(
            paths.is_empty() && matches!(last, Message::Reading { .. }),
            "{reading}: {last:?}"
        );
    }
}

#[test]
fn snapshots_of_drives_that_are_gone_are_deleted() {
    let data = std::env::temp_dir().join(format!("rsexplorer-index-old-{}", std::process::id()));
    crate::remove_test_files(&data);
    fs::create_dir_all(&data).unwrap();
    for name in [
        "00000000ABCD1234-T.idx",
        "0000000000000001-X.idx",
        "0000000000000001-X.tmp",
        "service.log",
    ] {
        fs::write(data.join(name), b"names").unwrap();
    }
    let mut engine = Engine::with_trees([('T', SERIAL, sample())]);
    Arc::get_mut(&mut engine).unwrap().data = data.clone();
    engine.forget_absent_drives();
    let mut left: Vec<_> = fs::read_dir(&data)
        .unwrap()
        .map(|file| file.unwrap().file_name())
        .collect();
    left.sort();
    crate::remove_test_files(&data);
    assert_eq!(left, ["00000000ABCD1234-T.idx", "service.log"]);
}

#[test]
fn a_log_that_cant_be_opened_still_takes_lines() {
    let missing = std::env::temp_dir().join(format!("rsexplorer-no-log-{}", std::process::id()));
    Log::open(&missing.join("service.log")).line("nothing to write to");
    assert!(!missing.exists());
}
