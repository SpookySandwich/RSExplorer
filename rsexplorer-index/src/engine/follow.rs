//! Builds a drive's index from its snapshot or by reading the disk, and keeps it current from the change
//! journal. Covers the replay, periodic snapshots, and restarts after a failure.

use super::stop::question_bit;
use super::watch::{Idle, Watch};
use super::{Engine, RETRY_LATE, Slot, ms};
use crate::proto::{DriveState, DriveStatus};
use crate::snapshot::{self, Meta};
use crate::tree::{IdMap, RecordState, Tree};
use crate::usn::{self, Change};
use crate::volume::{Journal, JournalError, Volume};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::PoisonError;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How often a journal is polled when it can't be waited on, because its watcher failed or couldn't start.
const POLL: Duration = Duration::from_millis(250);

/// How long changes gather before they are read, after the journal reports news and between small batches.
/// A burst then arrives as a few batches, not thousands.
const SETTLE: Duration = Duration::from_millis(5);

/// Batches smaller than this wait `SETTLE` for the next one.
const SMALL_BATCH: usize = 64;

/// How many bytes of journal one batch reads at most, so a backlog is applied in pieces of bounded memory.
const BATCH_BYTES: usize = 4 << 20;

/// How many records one batch touches at most: each keeps its state until the batch is applied.
const BATCH_RECORDS: usize = 1 << 14;

/// The longest an idle drive sleeps, so a replaced journal is noticed even when the journal itself reports nothing.
const IDLE_CHECK: Duration = Duration::from_mins(5);

/// Changes this recent are read again after a scan, because the MFT on disk can lag behind the journal.
const SCAN_REPLAY: Duration = Duration::from_mins(10);

const SAVE_EVERY: Duration = Duration::from_mins(30);

const COMPACT_EVERY: Duration = Duration::from_hours(1);

/// How long the hourly compaction can be deferred while searches are active.
const MAX_COMPACT_DEFER: Duration = Duration::from_mins(5);

const RETRY_AFTER: Duration = Duration::from_secs(30);

/// How long records that couldn't be read rest before they are tried again, at first.
const UNREAD_AFTER: Duration = Duration::from_secs(1);

/// How many of them are tried at a time.
const UNREAD_AT_ONCE: usize = 1000;

/// A failed step of `Engine::follow` that did not stop it.
fn retry(what: &str, e: &io::Error) -> Restart {
    Restart::Retry(format!("{what}: {e}"))
}

/// Why a snapshot that `meta` describes can't be used on the drive with serial number `serial` and `journal`. None
/// when it can be.
pub(super) fn set_aside(meta: &Meta, serial: u64, journal: &Journal) -> Option<&'static str> {
    if meta.volume_serial != serial {
        return Some("the snapshot is of another drive");
    }
    if meta.journal_id != journal.id || meta.next_usn < journal.first_usn || meta.next_usn > journal.next_usn {
        return Some("the journal no longer reaches back to the snapshot");
    }
    None
}

/// `ago` before now, as a `FILETIME`.
fn filetime_before(ago: Duration) -> i64 {
    /// The ticks of 100 ns from 1601 to 1970.
    const UNIX_EPOCH_TICKS: i64 = 116_444_736_000_000_000;
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .saturating_sub(ago);
    i64::try_from(since.as_nanos() / 100).map_or(i64::MAX, |ticks| ticks.saturating_add(UNIX_EPOCH_TICKS))
}

/// Where the journal replay starts, and where the index came from.
struct Start {
    cursor: i64,
    /// Only changes since this FILETIME are reread, because the index was just read from the disk.
    since: Option<i64>,
    /// Records the disk couldn't give.
    unread: Unread,
}

/// How far the journal was read.
#[derive(Default)]
struct Reading {
    /// The position the index is current to.
    cursor: i64,
    /// What the journal said of files since the index last caught up with it, and of those whose changes went on then. One
    /// batch can say that a file was written, and a later one that it has another name, or that it was closed long after.
    /// Only together they say what its folders don't know.
    said: IdMap<Change>,
}

/// Records whose state isn't known: something changed in them, and they couldn't be read since. While there are any,
/// no search is answered, because one of them may hold what it looks for.
#[derive(Default)]
struct Unread {
    records: IdMap<Change>,
    /// When to try them again, and how long to wait after that.
    next: Option<(Instant, Duration)>,
}

impl Unread {
    /// Takes in how reading record `number` went.
    fn note(&mut self, number: u32, change: Change, read: bool) {
        if read {
            self.records.remove(&number);
        } else {
            self.records.insert(number, change);
        }
    }

    /// Whether some are due to be tried again.
    fn due(&mut self) -> bool {
        if self.records.is_empty() {
            self.next = None;
            return false;
        }
        let (at, pause) = *self
            .next
            .get_or_insert_with(|| (Instant::now() + UNREAD_AFTER, UNREAD_AFTER));
        if Instant::now() < at {
            return false;
        }
        let pause = (pause * 2).min(IDLE_CHECK);
        self.next = Some((Instant::now() + pause, pause));
        true
    }
}

/// State `Engine::keep_current` carries between rounds.
struct Upkeep {
    reading: Reading,
    unread: Unread,
    /// Changes since the last snapshot.
    dirty: bool,
    saved_at: Instant,
    compacted_at: Instant,
}

impl Upkeep {
    /// Time until something is due.
    fn next_due(&self) -> Duration {
        let mut due = IDLE_CHECK;
        if self.dirty {
            due = due.min(SAVE_EVERY.saturating_sub(self.saved_at.elapsed()));
        }
        if let Some((at, _)) = self.unread.next {
            due = due.min(at.saturating_duration_since(Instant::now()));
        }
        due.max(UNREAD_AFTER)
    }
}

/// What reading a batch of the journal did.
pub(super) struct Applied {
    /// How many journal records it held.
    pub(super) records: usize,
    /// Whether it read the journal to its end, so that the index holds all that happened before it began.
    pub(super) to_the_end: bool,
}

/// A journal's pages as `Engine::apply` reads them, so a test can give them.
pub(super) trait Pages {
    /// Reads records from `start` into `buf`, returning how many bytes they fill.
    ///
    /// # Errors
    ///
    /// `Lost` when the records at `start` are gone, and `Io` for any other error from reading them.
    fn read(&self, start: i64, buf: &mut [u8]) -> Result<usize, JournalError>;
    /// The current state of a record, `None` for a deleted file.
    ///
    /// # Errors
    ///
    /// When it can't be read.
    fn state(&self, number: u32) -> io::Result<Option<RecordState>>;
}

/// The volume's journal with this id.
struct VolumePages<'a>(&'a Volume, u64);

impl Pages for VolumePages<'_> {
    fn read(&self, start: i64, buf: &mut [u8]) -> Result<usize, JournalError> {
        self.0.read_journal(start, self.1, buf)
    }

    fn state(&self, number: u32) -> io::Result<Option<RecordState>> {
        self.0.record_state(number)
    }
}

/// What reading a batch of journal pages gathered, before their states are read.
struct Gathered {
    /// How many journal records the pages held.
    records: usize,
    /// The records they name, and which of them may have changed since the index last read them.
    touched: IdMap<bool>,
    /// Where the next batch starts.
    next: i64,
    to_the_end: bool,
    /// Why reading stopped early: what was read before it is still applied.
    failure: Option<Restart>,
}

#[derive(Debug)]
pub(super) enum Restart {
    /// The journal can't bring the index up to date. Read the MFT again now.
    Rescan(String),
    /// Something failed, such as the drive going away or a read error. Try again later.
    Retry(String),
    /// The journal can't be followed even right after the MFT was read. Try again much later.
    Broken(String),
    /// A panic, which can leave the index damaged. Drop it and try again after a longer wait.
    Panicked,
}

impl Engine {
    pub(super) fn worker(&self, slot: &Slot) {
        self.keep_following(slot, RETRY_LATE, |rescan| self.follow(slot, rescan));
    }

    /// Calls `follow` until the service stops, again after each failure. The argument tells `follow` whether to
    /// read the drive instead of loading its snapshot.
    pub(super) fn keep_following(
        &self,
        slot: &Slot,
        after_panic: Duration,
        follow: impl Fn(bool) -> Result<(), Restart>,
    ) {
        let mut rescan = false;
        let mut panicked = false;
        let mut last_rescan: Option<Instant> = None;
        loop {
            let what = format!("the index of {}:", slot.letter);
            let followed = self.log.catch(&what, || follow(rescan));
            // Whatever ended it, the index is no longer kept current.
            slot.stop_answering();
            let (why, wait) = match followed.unwrap_or(Err(Restart::Panicked)) {
                Ok(()) => return,
                Err(Restart::Rescan(why)) => {
                    self.log.line(&format!("{}: {why}; reading the MFT again", slot.letter));
                    slot.status().state = DriveState::Reading;
                    // A journal that keeps failing must not cause back-to-back full reads of the disk.
                    if last_rescan.is_some_and(|at| at.elapsed() < Duration::from_secs(60))
                        && self.stop.sleep(RETRY_AFTER)
                    {
                        return;
                    }
                    (rescan, last_rescan) = (true, Some(Instant::now()));
                    continue;
                }
                Err(Restart::Retry(why)) => (why, RETRY_AFTER),
                Err(Restart::Broken(why)) => (why, after_panic),
                Err(Restart::Panicked) => {
                    // Try the snapshot first, because reading the drive again is slow.
                    (rescan, panicked) = (panicked, true);
                    ("the index panicked".to_string(), after_panic)
                }
            };
            self.log
                .line(&format!("{}: {why}; trying again in {}s", slot.letter, wait.as_secs()));
            slot.status().state = DriveState::Failed;
            *slot.tree.write().unwrap_or_else(PoisonError::into_inner) = Tree::default();
            if self.stop.sleep(wait) {
                return;
            }
            slot.status().state = DriveState::Reading;
        }
    }

    /// Builds the drive's index and keeps it current until stopped.
    ///
    /// # Errors
    ///
    /// `Retry` when the drive, its change journal or the disk can't be read; `Rescan` when the journal no longer
    /// reaches back far enough to bring the index up to date; `Broken` when it can't even after the MFT was read.
    fn follow(&self, slot: &Slot, rescan: bool) -> Result<(), Restart> {
        let volume = Volume::open(slot.letter).map_err(|e| retry("can't open the drive", &e))?;
        let journal = self.open_journal(&volume, slot.letter)?;
        let path = self.snapshot_path(&volume, slot.letter);
        let started = Instant::now();
        let mut page = vec![0u8; 1 << 20];
        let Some(Start {
            cursor,
            since,
            mut unread,
        }) = self.build_index(slot, &volume, &journal, &path, rescan)?
        else {
            return Ok(());
        };
        let pages = VolumePages(&volume, journal.id);
        let question = slot.asked.load(Ordering::SeqCst);
        let mut reading = Reading {
            cursor,
            ..Reading::default()
        };
        let mut replayed = 0;
        loop {
            let read = match self.apply(&pages, slot, &mut reading, since, &mut unread, &mut page) {
                // A busy drive's journal can drop its oldest records during the read. What is left suffices
                // if it still reaches back to the journal's position when the read began, because every
                // change the read could have missed comes after that.
                Err(Restart::Rescan(why)) if since.is_some() => match volume.journal() {
                    Ok(Some(now))
                        if now.id == journal.id
                            && now.first_usn > reading.cursor
                            && now.first_usn <= journal.next_usn =>
                    {
                        reading.cursor = now.first_usn;
                        continue;
                    }
                    _ => return Err(Restart::Broken(why)),
                },
                read => read?,
            };
            if self.stop.is_set() {
                return Ok(());
            }
            replayed += read.records;
            if read.to_the_end {
                break;
            }
        }
        // What reading the drive and its journal took is not needed again.
        crate::win::give_back();
        self.mark_ready(slot, since.is_none(), ms(started));
        slot.caught_up(question, unread.records.len());
        slot.start_answering(volume.serial as u32);
        let mut up = Upkeep {
            reading,
            unread,
            // A snapshot that needed the journal to catch up is saved again before long, a new index now.
            dirty: since.is_some() || replayed > 0,
            saved_at: Instant::now(),
            compacted_at: Instant::now(),
        };
        if since.is_some() {
            self.save(slot, &volume, &journal, &path, &mut up);
        }
        self.keep_current(slot, &volume, &journal, &path, up, &mut page)
    }

    /// The drive's change journal, created if it was off.
    ///
    /// # Errors
    ///
    /// `Retry` when the journal can't be read or turned on, or is still missing after it was turned on.
    fn open_journal(&self, volume: &Volume, letter: char) -> Result<Journal, Restart> {
        let read = || volume.journal().map_err(|e| retry("can't read the change journal", &e));
        if let Some(journal) = read()? {
            return Ok(journal);
        }
        volume
            .create_journal()
            .map_err(|e| retry("can't turn the change journal on", &e))?;
        self.log.line(&format!("{letter}: turned the change journal on"));
        read()?.ok_or_else(|| Restart::Retry("no change journal".into()))
    }

    /// The drive's snapshot path. Snapshots of other drives that had this letter are deleted.
    fn snapshot_path(&self, volume: &Volume, letter: char) -> PathBuf {
        // The name has serial and letter, because a cloned disk next to its original has the same serial and journal.
        let name = format!("{:016X}-{letter}.idx", volume.serial);
        self.delete_snapshots(|of, file| of == letter && file != name);
        self.data.join(name)
    }

    /// Puts the drive's index in the slot, from its snapshot or by reading the disk. `None` if stopped
    /// while reading.
    ///
    /// # Errors
    ///
    /// `Retry` when the disk can't be read.
    fn build_index(
        &self,
        slot: &Slot,
        volume: &Volume,
        journal: &Journal,
        path: &Path,
        rescan: bool,
    ) -> Result<Option<Start>, Restart> {
        if !rescan && let Some((tree, meta)) = self.load(slot.letter, path, volume, journal) {
            *slot.tree.write().unwrap_or_else(PoisonError::into_inner) = tree;
            return Ok(Some(Start {
                cursor: meta.next_usn,
                since: None,
                unread: Unread::default(),
            }));
        }
        *slot.status() = DriveStatus {
            drive: format!("{}:", slot.letter),
            ..Default::default()
        };
        // An index that is replaced takes as much memory as the new one.
        *slot.tree.write().unwrap_or_else(PoisonError::into_inner) = Tree::default();
        let started = Instant::now();
        let since = filetime_before(SCAN_REPLAY);
        let progress = |done: u64, total: u64| {
            let mut status = slot.status();
            (status.done, status.total) = (done, total);
            !self.stop.is_set()
        };
        let (tree, left_out) = match volume.scan(&progress) {
            Ok(scanned) => scanned,
            Err(_) if self.stop.is_set() => return Ok(None),
            Err(e) => return Err(retry("can't read the MFT", &e)),
        };
        self.log.line(&format!(
            "{}: read the MFT in {:.0} ms, {} records left over",
            slot.letter,
            ms(started),
            left_out.len()
        ));
        *slot.tree.write().unwrap_or_else(PoisonError::into_inner) = tree;
        // The whole journal is replayed, for it says which files are still open, but only recent changes are reread.
        Ok(Some(Start {
            cursor: journal.first_usn,
            since: Some(since),
            unread: Unread {
                records: left_out.into_iter().map(|n| (n, Change::default())).collect(),
                next: None,
            },
        }))
    }

    /// Marks the drive ready and logs what the index holds.
    fn mark_ready(&self, slot: &Slot, from_snapshot: bool, built_in: f64) {
        {
            let mut status = slot.status();
            status.state = DriveState::Ready;
            status.from_snapshot = from_snapshot;
            status.built_in = built_in;
            status.done = status.total;
        }
        let stats = slot.tree.read().unwrap_or_else(PoisonError::into_inner).stats();
        self.log.line(&format!(
            "{}: ready in {built_in:.0} ms: {} files, {} folders, {} MB in memory",
            slot.letter,
            stats.files,
            stats.folders,
            stats.memory >> 20
        ));
    }

    /// Applies the journal as it grows, answers the searches that wait for that, and saves the snapshot now and
    /// then, until stopped.
    ///
    /// # Errors
    ///
    /// `Rescan` when the journal no longer reaches back far enough, and `Retry` when it can't be read.
    fn keep_current(
        &self,
        slot: &Slot,
        volume: &Volume,
        journal: &Journal,
        path: &Path,
        mut up: Upkeep,
        page: &mut [u8],
    ) -> Result<(), Restart> {
        let pages = VolumePages(volume, journal.id);
        // A thread waits in the journal for news. If it can't start, the loop polls instead.
        let mut watch = volume
            .waiter()
            .ok()
            .and_then(|w| Watch::start(Box::new(w), self.stop.shared(), slot.letter));
        loop {
            if self.stop.is_set() {
                self.save(slot, volume, journal, path, &mut up);
                return Ok(());
            }
            let read = self.catch_up(&pages, slot, &mut up, page)?;
            if read.records > 0 {
                up.dirty = true;
                if read.records < SMALL_BATCH {
                    self.stop.sleep(SETTLE);
                }
                continue;
            }
            if up.saved_at.elapsed() > SAVE_EVERY {
                self.save(slot, volume, journal, path, &mut up);
            }
            if up.compacted_at.elapsed() > COMPACT_EVERY {
                self.compact_if_idle(slot, &mut up);
            }
            let Some(watching) = watch.as_mut() else {
                self.stop.wait_poke(question_bit(slot.letter), POLL);
                continue;
            };
            // Sleep until the journal has news, a search asks, or another task is due.
            match watching.wait(up.reading.cursor, journal.id, up.next_due()) {
                Idle::Changed => {
                    self.stop.sleep(SETTLE);
                }
                Idle::Failed => watch = None,
                Idle::Asked | Idle::Stopped | Idle::TimedOut => {}
            }
        }
    }

    /// Reads one batch of the journal and tells the searches that wait when it was the last there is.
    ///
    /// # Errors
    ///
    /// As [`Engine::apply`].
    fn catch_up(&self, pages: &impl Pages, slot: &Slot, up: &mut Upkeep, page: &mut [u8]) -> Result<Applied, Restart> {
        // Asked before the journal is read: what is asked later may be about changes this reading misses.
        let question = slot.asked.load(Ordering::SeqCst);
        if up.unread.due() {
            let some = up.unread.records.iter().take(UNREAD_AT_ONCE);
            let said: IdMap<Change> = some.map(|(&n, &change)| (n, change)).collect();
            let again = said.keys().map(|&n| (n, true)).collect();
            self.take_in(pages, slot, again, &said, &mut up.unread);
        }
        let read = self.apply(pages, slot, &mut up.reading, None, &mut up.unread, page)?;
        if read.to_the_end {
            slot.caught_up(question, up.unread.records.len());
        }
        Ok(read)
    }

    /// Compacts the names if needed. Skipped while searches are being served, unless that has already waited
    /// [`MAX_COMPACT_DEFER`].
    fn compact_if_idle(&self, slot: &Slot, up: &mut Upkeep) {
        let busy = self.active_requests.load(Ordering::Relaxed) > 0;
        if busy && up.compacted_at.elapsed() <= COMPACT_EVERY + MAX_COMPACT_DEFER {
            return;
        }
        let needed = slot.tree.read().unwrap_or_else(PoisonError::into_inner).needs_compact();
        if needed {
            slot.tree.write().unwrap_or_else(PoisonError::into_inner).compact();
        }
        up.compacted_at = Instant::now();
    }

    /// The last snapshot, if the journal still reaches back to its cursor.
    fn load(&self, letter: char, path: &Path, volume: &Volume, journal: &Journal) -> Option<(Tree, Meta)> {
        let started = Instant::now();
        let (tree, meta) = match snapshot::load(path) {
            Ok(loaded) => loaded,
            Err(e) => {
                if path.exists() {
                    self.log.line(&format!("{letter}: snapshot unusable ({e})"));
                }
                return None;
            }
        };
        if let Some(why) = set_aside(&meta, volume.serial, journal) {
            self.log.line(&format!("{letter}: {why}"));
            return None;
        }
        self.log
            .line(&format!("{letter}: loaded the snapshot in {:.0} ms", ms(started)));
        Some((tree, meta))
    }

    /// Saves the snapshot if anything changed since the last one.
    fn save(&self, slot: &Slot, volume: &Volume, journal: &Journal, path: &Path, up: &mut Upkeep) {
        up.saved_at = Instant::now();
        // A snapshot says nothing of records that couldn't be read. Without them it would pass for whole after a
        // restart, so the one from before stays, and the journal brings them up again.
        if !up.dirty || !up.unread.records.is_empty() {
            return;
        }
        let meta = Meta {
            volume_serial: volume.serial,
            journal_id: journal.id,
            next_usn: up.reading.cursor,
        };
        // Written under the tree's read lock, then flushed and renamed without it, so journal writes and searches
        // queued behind don't wait on the disk for long.
        let written = {
            let tree = slot.tree.read().unwrap_or_else(PoisonError::into_inner);
            snapshot::write(path, &tree, &meta)
        };
        match written.and_then(snapshot::Written::finish) {
            Ok(()) => {
                up.dirty = false;
                self.log.line(&format!(
                    "{}: saved the snapshot in {:.0} ms",
                    slot.letter,
                    ms(up.saved_at)
                ));
            }
            Err(e) => self
                .log
                .line(&format!("{}: couldn't save the snapshot: {e}", slot.letter)),
        }
    }

    /// Reads the next journal pages, up to [`BATCH_BYTES`] and [`BATCH_RECORDS`], and updates every record they
    /// touched. A page that fails to read ends the batch, which is applied before the failure returns.
    ///
    /// # Errors
    ///
    /// `Rescan` when the journal no longer reaches back to where it was read, or can't be read on from there, and `Retry` when
    /// it can't be read.
    fn apply(
        &self,
        pages: &impl Pages,
        slot: &Slot,
        reading: &mut Reading,
        since: Option<i64>,
        unread: &mut Unread,
        page: &mut [u8],
    ) -> Result<Applied, Restart> {
        let gathered = self.gather(pages, reading, since, page);
        self.take_in(pages, slot, gathered.touched, &reading.said, unread);
        if let Some(failure) = gathered.failure {
            return Err(failure);
        }
        reading.cursor = gathered.next;
        if gathered.to_the_end {
            reading.said.retain(|_, change| change.begun.is_some());
            reading.said.shrink_to_fit();
        }
        Ok(Applied {
            records: gathered.records,
            to_the_end: gathered.to_the_end,
        })
    }

    /// Reads the current state of each record that may have changed, and puts what is known of all in the tree. `said` is what
    /// the journal says of them.
    fn take_in(
        &self,
        pages: &impl Pages,
        slot: &Slot,
        touched: IdMap<bool>,
        said: &IdMap<Change>,
        unread: &mut Unread,
    ) {
        let before = unread.records.len();
        // Read before taking the lock, so searches don't wait on the disk. A record that can't be read now is left
        // unchanged, and remembered.
        let mut states: Vec<(u32, Option<RecordState>)> = Vec::new();
        let mut known: Vec<(u32, Change)> = Vec::new();
        for (number, reread) in touched {
            // It says nothing of a folder that gained or lost a name.
            let change = said.get(&number).copied().unwrap_or_default();
            if !reread && !unread.records.contains_key(&number) {
                known.push((number, change));
                continue;
            }
            let state = pages.state(number);
            unread.note(number, change, state.is_ok());
            if let Ok(state) = state {
                states.push((number, state.map(|state| RecordState { change, ..state })));
            }
        }
        if unread.records.len() > before {
            self.log.line(&format!(
                "{}: {} records can't be read, so it answers no search",
                slot.letter,
                unread.records.len()
            ));
        }
        if states.is_empty() && known.is_empty() {
            return;
        }
        let mut tree = slot.tree.write().unwrap_or_else(PoisonError::into_inner);
        for (number, state) in &states {
            match state {
                Some(state) => tree.set_record(*number, state),
                None => tree.remove_record(*number),
            }
        }
        for (number, change) in known {
            tree.note(number, change);
        }
    }

    /// Reads on in the journal, and names the records that the pages touch.
    fn gather(&self, pages: &impl Pages, reading: &mut Reading, since: Option<i64>, page: &mut [u8]) -> Gathered {
        let mut at = reading.cursor;
        let mut gathered = Gathered {
            records: 0,
            touched: IdMap::default(),
            next: at,
            to_the_end: false,
            failure: None,
        };
        let mut bytes = 0;
        loop {
            let read = pages.read(at, page).map(|len| {
                let page = page.get(..len).unwrap_or_default();
                (len, usn::parse_page(page))
            });
            let (len, next, records) = match read {
                Ok((len, Some((next, records, 0)))) => (len, next, records),
                Ok(_) => {
                    // What such a record said is lost, and with it the index's claim to hold everything.
                    gathered.failure = Some(Restart::Rescan("a page of the change journal can't be read".into()));
                    return gathered;
                }
                Err(JournalError::Lost) => {
                    gathered.failure = Some(Restart::Rescan(
                        "the change journal no longer goes back far enough".into(),
                    ));
                    return gathered;
                }
                Err(JournalError::Io(e)) => {
                    gathered.failure = Some(retry("can't read the change journal", &e));
                    return gathered;
                }
            };
            if records.is_empty() {
                gathered.next = next.max(at);
                gathered.to_the_end = true;
                return gathered;
            }
            // One state a record for the whole batch: a record on several pages is read once.
            usn::touch(&mut gathered.touched, &mut reading.said, &records, since);
            gathered.records += records.len();
            bytes += len;
            if next <= at {
                gathered.failure = Some(Restart::Rescan("the change journal doesn't move on".into()));
                return gathered;
            }
            at = next;
            gathered.next = at;
            if bytes >= BATCH_BYTES || gathered.touched.len() >= BATCH_RECORDS || self.stop.is_set() {
                return gathered;
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
