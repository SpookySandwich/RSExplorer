//! Tests of how an index follows its drive, on a drive in memory with a journal of its own.

use super::super::tests::{SERIAL, ask, in_folder};
use super::*;
use crate::proto::Message;
use crate::query::tests::random;
use crate::tree::tests::{dir, file, find};
use crate::tree::{ROOT, make_ref};
use crate::usn::tests::record;
use crate::usn::{
    REASON_CLOSE, REASON_FILE_CREATE, REASON_FILE_DELETE, REASON_HARD_LINK_CHANGE, REASON_RENAME_NEW_NAME,
};
use crate::wanted::Test;
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};

/// A drive in memory: what each file record says now, and the journal of what changed. A position in the journal is
/// the byte a record starts at, as on a real one.
#[derive(Default)]
struct Drive {
    records: BTreeMap<u32, RecordState>,
    journal: Vec<(i64, Vec<u8>)>,
    end: i64,
    /// What is before this is gone.
    first: i64,
    unreadable: HashSet<u32>,
    /// The next page read comes back like this.
    page: Option<fn(&mut Vec<u8>)>,
    fails: bool,
}

impl Drive {
    /// Adds a record to the journal.
    fn say(&mut self, n: u32, reason: u32) {
        let entry = record(self.end, make_ref(n, 1), make_ref(ROOT, 5), reason, "some name");
        self.journal.push((self.end, entry));
        self.end += i64::try_from(self.journal.last().unwrap().1.len()).unwrap();
    }

    /// `record` takes its time from its position, a microsecond to a byte.
    fn wait_minutes(&mut self, minutes: i64) {
        self.end += minutes * 60_000_000;
    }

    fn change(&mut self, n: u32, state: Option<RecordState>, reason: u32) {
        self.say(n, reason | REASON_CLOSE);
        match state {
            Some(state) => self.records.insert(n, state),
            None => self.records.remove(&n),
        };
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .records
            .values()
            .flat_map(|state| {
                state
                    .names
                    .iter()
                    .map(|(_, name)| crate::wtf8::lossy(name.as_bytes()).into_owned())
            })
            .collect();
        names.sort();
        names
    }
}

impl Pages for Mutex<Drive> {
    fn read(&self, start: i64, buf: &mut [u8]) -> Result<usize, JournalError> {
        let mut drive = self.lock().unwrap();
        if drive.fails {
            return Err(JournalError::Io(io::Error::other("the drive went away")));
        }
        if start < drive.first {
            return Err(JournalError::Lost);
        }
        let mut page = vec![0; 8];
        let mut next = start;
        for (at, entry) in drive.journal.iter().skip_while(|(at, _)| *at < start) {
            if page.len() + entry.len() > buf.len() {
                break;
            }
            page.extend_from_slice(entry);
            next = at + i64::try_from(entry.len()).unwrap();
        }
        page[..8].copy_from_slice(&next.to_le_bytes());
        if let Some(damage) = drive.page.take() {
            damage(&mut page);
        }
        buf[..page.len()].copy_from_slice(&page);
        Ok(page.len())
    }

    fn state(&self, number: u32) -> io::Result<Option<RecordState>> {
        let drive = self.lock().unwrap();
        if drive.unreadable.contains(&number) {
            return Err(io::Error::other("a bad sector"));
        }
        Ok(match number {
            ROOT => Some(dir(5, &[])),
            _ => drive.records.get(&number).cloned(),
        })
    }
}

fn upkeep() -> Upkeep {
    Upkeep {
        reading: Reading::default(),
        unread: Unread::default(),
        dirty: false,
        saved_at: Instant::now(),
        compacted_at: Instant::now(),
    }
}

/// An index that answers and knows nothing yet, and its drive.
fn empty() -> (Arc<Engine>, Arc<Slot>, Mutex<Drive>, Upkeep) {
    let mut tree = Tree::default();
    tree.set_record(ROOT, &dir(5, &[]));
    let engine = Engine::with_trees([('T', SERIAL, tree)]);
    let slot = engine.slot('T').unwrap();
    slot.following().answered = 0;
    (engine, slot, Mutex::default(), upkeep())
}

/// Follows `drive` on a thread of its own, as `keep_current` does a real one, while `test` runs.
fn followed(drive: Mutex<Drive>, mut up: Upkeep, engine: &Arc<Engine>, test: impl FnOnce(&Mutex<Drive>)) {
    let slot = engine.slot('T').unwrap();
    let drive = &drive;
    std::thread::scope(|scope| {
        let worker = scope.spawn(move || {
            let mut page = vec![0; 1 << 10];
            while !engine.stop.is_set() {
                if engine.catch_up(drive, &slot, &mut up, &mut page).unwrap().records == 0 {
                    engine.stop.wait_poke(question_bit('T'), Duration::from_secs(60));
                }
            }
        });
        // Ends the worker whatever becomes of the test, or its failure would wait forever.
        let tested = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| test(drive)));
        engine.stop.set();
        worker.join().unwrap();
        if let Err(panic) = tested {
            std::panic::resume_unwind(panic);
        }
    });
}

/// The records that are to be read again.
fn read_again(gathered: &Gathered) -> Vec<u32> {
    let again = gathered.touched.iter().filter(|(_, reread)| **reread);
    let mut again: Vec<u32> = again.map(|(n, _)| *n).collect();
    again.sort_unstable();
    again
}

/// The heart of a trusted answer: whatever was made, renamed or deleted before a search began is in it as it is then,
/// however soon the search follows. Nothing here waits for the index on purpose.
#[test]
fn a_search_knows_everything_that_happened_before_it() {
    let (engine, _, drive, up) = empty();
    let everything = in_folder(ROOT, 5, Test::anything());
    followed(drive, up, &engine, |drive| {
        let mut next = random();
        let mut made = 100;
        for round in 0..2_000 {
            for _ in 0..=next(3) {
                let mut drive = drive.lock().unwrap();
                let some = drive.records.keys().nth(next(drive.records.len() + 1)).copied();
                let name = format!("{round} {}.txt", next(1_000_000));
                let state = file(1, &[(ROOT, &name)]);
                match some {
                    Some(n) if next(2) == 0 => drive.change(n, None, REASON_FILE_DELETE),
                    Some(n) => drive.change(n, Some(state), REASON_RENAME_NEW_NAME),
                    None => {
                        made += 1;
                        drive.change(made, Some(state), REASON_FILE_CREATE);
                    }
                }
            }
            let names = drive.lock().unwrap().names();
            let count = names.len() as u64;
            assert_eq!(
                ask(&engine, &everything),
                (names, Message::Done { count }),
                "round {round}"
            );
        }
    });
}

#[test]
fn a_record_that_cannot_be_read_ends_the_answers_until_it_can() {
    let (engine, slot, drive, mut up) = empty();
    let mut page = vec![0; 1 << 16];
    drive
        .lock()
        .unwrap()
        .change(100, Some(file(1, &[(ROOT, "a.txt")])), REASON_FILE_CREATE);
    drive.lock().unwrap().unreadable.insert(100);
    let mut catch_up = |up: &mut Upkeep| {
        // Every question counts as asked before this reading, as nothing reads again for the ones below.
        slot.asked.store(1 << 40, Ordering::SeqCst);
        let read = engine.catch_up(&drive, &slot, up, &mut page).unwrap();
        slot.asked.store(0, Ordering::SeqCst);
        read
    };
    assert_eq!(catch_up(&mut up).records, 1);
    catch_up(&mut up);
    assert_eq!(engine.status().drives[0].unread, 1);
    let everything = in_folder(ROOT, 5, Test::anything());
    // One of its names may be what a search looks for.
    assert!(matches!(ask(&engine, &everything).1, Message::Elsewhere(why) if why.contains("couldn't be read")));

    // It rests a while before it is tried again, longer each time.
    assert!(up.unread.next.is_some_and(|(at, _)| at > Instant::now()));
    drive.lock().unwrap().unreadable.clear();
    catch_up(&mut up);
    assert_eq!(up.unread.records.len(), 1, "not yet");
    up.unread.next = Some((Instant::now(), UNREAD_AFTER));
    catch_up(&mut up);
    assert!(up.unread.records.is_empty());
    assert_eq!(up.unread.next.map(|(_, pause)| pause), Some(UNREAD_AFTER * 2));
    assert_eq!(
        ask(&engine, &everything),
        (vec!["a.txt".into()], Message::Done { count: 1 })
    );
}

/// A journal the index can't follow without a gap sends it back to read the drive, or to try again later. What came
/// before the gap is still taken in.
#[test]
fn a_gap_in_the_journal_is_never_passed_over() {
    type Break = fn(&mut Drive);
    let breaks: [(&str, Break, bool); 5] = [
        ("lost", |drive| drive.first = i64::MAX, true),
        (
            "a record cut short",
            |drive| drive.page = Some(|page| page.truncate(page.len() - 8)),
            true,
        ),
        (
            "a record of no known kind",
            |drive| drive.page = Some(|page| page[12] = 9),
            true,
        ),
        (
            "a position that stays",
            |drive| drive.page = Some(|page| page[..8].copy_from_slice(&0i64.to_le_bytes())),
            true,
        ),
        ("gone", |drive| drive.fails = true, false),
    ];
    for (what, damage, rescan) in breaks {
        let (engine, slot, drive, mut up) = empty();
        let mut page = vec![0; 1 << 16];
        {
            let mut drive = drive.lock().unwrap();
            drive.change(100, Some(file(1, &[(ROOT, "a.txt")])), REASON_FILE_CREATE);
            damage(&mut drive);
        }
        let question = slot.following().answered;
        let ended = engine
            .catch_up(&drive, &slot, &mut up, &mut page)
            .map(|read| read.records);
        match ended {
            Err(Restart::Rescan(_)) => assert!(rescan, "{what}"),
            Err(Restart::Retry(_)) => assert!(!rescan, "{what}"),
            other => panic!("{what}: {other:?}"),
        }
        assert_eq!(
            slot.following().answered,
            question,
            "{what}: no question counts as answered"
        );
    }
    // Two pages, the second one lost: the first is taken in before the failure is said.
    let (engine, slot, drive, mut up) = empty();
    let mut page = vec![0; 100];
    drive
        .lock()
        .unwrap()
        .change(100, Some(file(1, &[(ROOT, "a.txt")])), REASON_FILE_CREATE);
    drive.lock().unwrap().page = Some(|_| {});
    let gathered = engine.gather(&drive, &mut Reading::default(), None, &mut page);
    assert_eq!((gathered.records, read_again(&gathered)), (1, vec![ROOT, 100]));
    drive.lock().unwrap().first = 1;
    assert!(engine.catch_up(&drive, &slot, &mut up, &mut page).is_err());
}

/// A program writes to a file and keeps it open. The journal says so once, and then nothing of how the file grows, though
/// its folder may show it. Whatever size is looked for, the file is not ruled out until it is closed.
#[test]
fn a_file_that_grows_while_it_is_open_is_found_by_any_size() {
    const EXTEND: u32 = 2;
    let (engine, slot, drive, mut up) = empty();
    let mut page = vec![0; 1 << 16];
    let mut find = |size: u64| {
        slot.asked.store(1 << 40, Ordering::SeqCst);
        engine.catch_up(&drive, &slot, &mut up, &mut page).unwrap();
        slot.asked.store(0, Ordering::SeqCst);
        ask(&engine, &in_folder(ROOT, 5, Test::Size(size, size))).0.len()
    };
    let grow = |size: u64| {
        let state = file(size, &[(ROOT, "program.log")]);
        drive.lock().unwrap().records.insert(100, state);
    };
    grow(0);
    drive.lock().unwrap().say(100, REASON_FILE_CREATE);
    drive.lock().unwrap().say(100, REASON_FILE_CREATE | EXTEND);
    assert_eq!(find(0), 1);
    grow(300 << 20);
    assert_eq!((find(300 << 20), find(0)), (1, 1), "the journal said nothing of it");
    drive
        .lock()
        .unwrap()
        .say(100, REASON_FILE_CREATE | EXTEND | REASON_CLOSE);
    assert_eq!((find(300 << 20), find(0)), (1, 0), "closed, it has one size again");
    // Of a file that stays open Windows says that it is closed, too, but only long after it was changed.
    drive.lock().unwrap().say(100, EXTEND);
    assert_eq!(find(5), 1);
    grow(400 << 20);
    drive.lock().unwrap().wait_minutes(21);
    drive.lock().unwrap().say(100, EXTEND | REASON_CLOSE);
    assert_eq!((find(400 << 20), find(5)), (1, 1));
    drive.lock().unwrap().say(100, EXTEND);
    assert_eq!(find(5), 1);
    drive.lock().unwrap().say(100, EXTEND | REASON_CLOSE);
    assert_eq!((find(400 << 20), find(5)), (1, 0));
    // Open again, and the drive is read anew: what the journal said before that still counts.
    drive.lock().unwrap().say(100, EXTEND);
    let since = Some(i64::MAX);
    let mut up = upkeep();
    engine
        .apply(&drive, &slot, &mut up.reading, since, &mut up.unread, &mut page)
        .unwrap();
    assert_eq!(ask(&engine, &in_folder(ROOT, 5, Test::Size(5, 5))).0.len(), 1);
}

/// A file was written through one of two names, and that name was deleted much later. When the drive is read for the first
/// time after all that, the two are in different pieces of the journal, and still say together that its folder is not told.
#[test]
fn what_a_backlog_says_of_a_file_adds_up_over_its_pieces() {
    const EXTEND: u32 = 2;
    const LINK: u32 = REASON_HARD_LINK_CHANGE;
    let (engine, slot, drive, mut up) = empty();
    let mut page = vec![0; 1 << 20];
    let state = file(50_000, &[(ROOT, "left.bin")]);
    slot.tree.write().unwrap().set_record(100, &state);
    {
        let mut drive = drive.lock().unwrap();
        drive.say(100, EXTEND);
        drive.say(100, EXTEND | REASON_CLOSE);
        for n in 0..2 * u32::try_from(BATCH_RECORDS).unwrap() {
            drive.say(1000 + n, REASON_CLOSE);
        }
        drive.say(100, LINK | REASON_CLOSE);
    }
    let mut pieces = 1;
    // All of it is older than the reading of the drive.
    let since = Some(i64::MAX);
    while !engine
        .apply(&drive, &slot, &mut up.reading, since, &mut up.unread, &mut page)
        .unwrap()
        .to_the_end
    {
        pieces += 1;
    }
    assert!(pieces > 1);
    assert_eq!(up.reading.said.len(), 0, "nothing is kept once it has caught up");
    let found = find(&slot.tree.read().unwrap(), &Test::Size(10, 10), ROOT, true);
    assert_eq!(found, ["left.bin"]);
}

/// A long backlog is taken in piece by piece, and no question is answered before its end.
#[test]
fn a_backlog_answers_nothing_until_its_end() {
    let (engine, slot, drive, mut up) = empty();
    let files = 3 * u32::try_from(BATCH_RECORDS).unwrap();
    for n in 100..100 + files {
        let state = file(1, &[(ROOT, &format!("{n}.txt"))]);
        drive.lock().unwrap().change(n, Some(state), REASON_FILE_CREATE);
    }
    let mut page = vec![0; 1 << 20];
    slot.asked.store(7, Ordering::SeqCst);
    let mut batches = 0;
    while !engine.catch_up(&drive, &slot, &mut up, &mut page).unwrap().to_the_end {
        assert_eq!(slot.following().answered, 0);
        batches += 1;
    }
    assert!(batches >= 2, "{batches} batches");
    assert_eq!(slot.following().answered, 7);
    assert_eq!(engine.status().drives[0].files, u64::from(files));
}

/// After the whole drive was read, the journal is replayed from its start, and only what is recent is read again.
#[test]
fn a_replay_reads_only_recent_changes_again() {
    let (engine, _, drive, _) = empty();
    for n in 100..110 {
        drive.lock().unwrap().change(n, None, REASON_FILE_DELETE);
    }
    let mut page = vec![0; 1 << 16];
    // The records of these tests are stamped with ten times their position.
    let half = drive.lock().unwrap().end / 2;
    let gathered = engine.gather(&drive, &mut Reading::default(), Some(half * 10), &mut page);
    assert_eq!(gathered.records, 10);
    assert_eq!(read_again(&gathered), [ROOT, 105, 106, 107, 108, 109]);
    assert_eq!(
        gathered.touched.len(),
        11,
        "the others still say what the folders don't know"
    );
}

#[test]
fn a_snapshot_is_used_only_on_its_own_drive_and_within_its_journal() {
    let journal = Journal {
        id: 7,
        first_usn: 100,
        next_usn: 200,
    };
    let meta = Meta {
        volume_serial: 1,
        journal_id: 7,
        next_usn: 150,
    };
    assert_eq!(set_aside(&meta, 1, &journal), None);
    for next_usn in [100, 200] {
        assert_eq!(set_aside(&Meta { next_usn, ..meta }, 1, &journal), None);
    }
    assert!(set_aside(&meta, 2, &journal).is_some(), "another drive");
    assert!(
        set_aside(&Meta { journal_id: 8, ..meta }, 1, &journal).is_some(),
        "a journal made anew"
    );
    // A journal that moved on, and one from before the snapshot, as when an older image of the drive is put back.
    for next_usn in [99, 201, i64::MIN, i64::MAX] {
        assert!(
            set_aside(&Meta { next_usn, ..meta }, 1, &journal).is_some(),
            "{next_usn}"
        );
    }
}

#[test]
fn a_time_before_now_is_a_filetime() {
    let now = filetime_before(Duration::ZERO);
    // Between 2026 and 2126.
    assert!(
        (134_116_992_000_000_000..165_674_592_000_000_000).contains(&now),
        "{now}"
    );
    let earlier = filetime_before(Duration::from_secs(60));
    assert!((now - earlier - 600_000_000).abs() < 50_000_000, "{}", now - earlier);
}
