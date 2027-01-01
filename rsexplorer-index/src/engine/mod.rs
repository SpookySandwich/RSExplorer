//! The running index: one worker per NTFS drive reads the MFT or loads the last snapshot, catches up
//! with the journal, then follows it. The engine also answers the program's searches.

#![forbid(unsafe_code)]

use crate::proto::{DriveState, DriveStatus, Message};
use crate::tree::Tree;
use crate::volume;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

mod accounts;
mod follow;
mod log;
mod queries;
#[cfg(feature = "rehearsal")]
mod rehearse;
mod stop;
#[cfg(test)]
mod tests;
mod watch;

pub(crate) use accounts::Accounts;
pub(crate) use log::Log;
pub(crate) use stop::Stop;

/// The error a write gets when the client has gone; the pipe server doesn't log it.
const ERROR_BROKEN_PIPE: i32 = windows::Win32::Foundation::ERROR_BROKEN_PIPE.0.cast_signed();

/// The wait after a panic or a broken journal. The same data can cause it again, and reading a whole drive is slow.
const RETRY_LATE: Duration = Duration::from_mins(10);

/// How long a search waits for the index to take in what changed before it. It takes milliseconds, and up to a
/// second or two while a snapshot is written.
const CATCH_UP: Duration = Duration::from_secs(10);

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

/// How far the index of a drive is to be trusted.
#[derive(Debug, Default)]
struct Following {
    /// The lower half of the volume's serial number while the index answers.
    serial: Option<u32>,
    /// How many times an index was put in place. An answer has to come from one of them.
    run: u64,
    /// The last question that came before a reading of the journal to its end: the index holds everything that
    /// happened on the drive before that question.
    answered: u64,
    /// How many records that changed couldn't be read. The index doesn't know what is in them.
    unread: usize,
}

/// One drive's index and its status.
struct Slot {
    letter: char,
    tree: RwLock<Tree>,
    status: Mutex<DriveStatus>,
    /// Never locked while waiting for `tree`: a search asks it while it holds the tree.
    following: Mutex<Following>,
    /// Wakes the searches that wait for `following`.
    followed: Condvar,
    /// How many questions were asked.
    asked: AtomicU64,
}

impl Slot {
    fn new(letter: char) -> Slot {
        Slot {
            letter,
            tree: RwLock::default(),
            status: Mutex::new(DriveStatus {
                drive: format!("{letter}:"),
                ..Default::default()
            }),
            following: Mutex::default(),
            followed: Condvar::new(),
            asked: AtomicU64::new(0),
        }
    }

    fn following(&self) -> MutexGuard<'_, Following> {
        self.following.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn status(&self) -> MutexGuard<'_, DriveStatus> {
        self.status.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The index in place answers from now on, once it has caught up with a question.
    fn start_answering(&self, serial: u32) {
        let mut following = self.following();
        following.serial = Some(serial);
        following.run += 1;
    }

    /// No search is answered until an index is in place again.
    fn stop_answering(&self) {
        self.following().serial = None;
        self.followed.notify_all();
    }

    /// The journal was read to its end after `question` was asked, and `unread` records are not known.
    fn caught_up(&self, question: u64, unread: usize) {
        let mut following = self.following();
        following.answered = following.answered.max(question);
        following.unread = unread;
        drop(following);
        self.followed.notify_all();
    }

    /// Waits until the index holds everything that happened on the drive before this call, and says which index
    /// that is.
    ///
    /// # Errors
    ///
    /// What to tell the program when the index can't answer: that the drive is still being read, or why it has to
    /// look elsewhere.
    fn current(&self, serial: u32, stop: &Stop, gone: &dyn Fn() -> bool) -> Result<u64, Message> {
        let elsewhere = |why: &str| Err(Message::Elsewhere(why.into()));
        let question = self.asked.fetch_add(1, Ordering::SeqCst) + 1;
        stop.poke(stop::question_bit(self.letter));
        let started = Instant::now();
        let mut following = self.following();
        loop {
            match following.serial {
                None => {
                    drop(following);
                    let status = self.status();
                    return match status.state {
                        DriveState::Failed => elsewhere("reading the drive failed"),
                        _ => Err(Message::Reading {
                            done: status.done,
                            total: status.total,
                        }),
                    };
                }
                Some(own) if own != serial => return elsewhere("another drive has this letter"),
                Some(_) => {}
            }
            if following.answered >= question {
                if following.unread > 0 {
                    return elsewhere("records that changed couldn't be read");
                }
                return Ok(following.run);
            }
            if started.elapsed() >= CATCH_UP || gone() || stop.is_set() {
                return elsewhere("the index is behind");
            }
            following = self
                .followed
                .wait_timeout(following, Duration::from_millis(50))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Whether the index numbered `run` is still the one in place. Asked while holding the tree, which is changed
    /// only after this says no.
    fn is_run(&self, run: u64) -> bool {
        let following = self.following();
        following.serial.is_some() && following.run == run
    }
}

struct RequestGuard<'a>(&'a AtomicUsize);

impl Drop for RequestGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(crate) struct Engine {
    data: PathBuf,
    slots: RwLock<Vec<Arc<Slot>>>,
    stop: Stop,
    workers: Mutex<Vec<JoinHandle<()>>>,
    /// Searches now running. Compaction waits until it is zero, because it holds the tree's write lock. The count
    /// is only advisory, so `Relaxed` is enough.
    active_requests: AtomicUsize,
    /// Whether the drives are indexed. Locked while that changes.
    running: Mutex<bool>,
    pub accounts: Accounts,
    pub log: Log,
}

impl Engine {
    fn begin_request(&self) -> RequestGuard<'_> {
        self.active_requests.fetch_add(1, Ordering::Relaxed);
        RequestGuard(&self.active_requests)
    }

    fn new(data: PathBuf, accounts: Accounts, log: Log) -> Engine {
        Engine {
            data,
            slots: RwLock::default(),
            stop: Stop::default(),
            workers: Mutex::default(),
            active_requests: AtomicUsize::new(0),
            running: Mutex::default(),
            accounts,
            log,
        }
    }

    pub(crate) fn start(data: PathBuf, accounts: Accounts) -> Arc<Engine> {
        let made = fs::create_dir_all(&data);
        let log = Log::open(&data.join("service.log"));
        if let Err(e) = made {
            log.line(&format!("couldn't create {}: {e}", data.display()));
        }
        let engine = Arc::new(Engine::new(data, accounts, log));
        engine.log.line(&format!("starting {}", crate::VERSION));
        engine.follow_accounts();
        engine
    }

    /// Indexes the drives while any account has the index on. Once none has, it takes no memory, and only the
    /// snapshots are kept, to start from the next time.
    pub(crate) fn follow_accounts(self: &Arc<Self>) {
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        let on = self.accounts.any_on();
        if on == *running {
            return;
        }
        *running = on;
        if on {
            self.index_drives();
        } else {
            self.end_workers();
            crate::win::give_back();
        }
    }

    fn index_drives(self: &Arc<Self>) {
        self.stop.reset();
        self.log.line("the index is on");
        self.discover();
        self.forget_absent_drives();
        // A drive can appear later, such as one that BitLocker had locked.
        let watcher = self.clone();
        let handle = thread::spawn(move || {
            while !watcher.stop.sleep(Duration::from_secs(60)) {
                watcher.log.catch("looking for drives", || watcher.discover());
            }
        });
        self.keep(handle);
    }

    fn keep(&self, worker: JoinHandle<()>) {
        self.workers.lock().unwrap_or_else(PoisonError::into_inner).push(worker);
    }

    /// Stops for good.
    pub(crate) fn stop(&self) {
        // Held to the end, so that no switch starts workers meanwhile.
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        *running = false;
        self.end_workers();
        self.log.line("stopped");
    }

    /// Stops every worker and lets go of its drive. Each saves its snapshot if anything changed since the last one.
    fn end_workers(&self) {
        self.stop.set();
        loop {
            let workers = std::mem::take(&mut *self.workers.lock().unwrap_or_else(PoisonError::into_inner));
            if workers.is_empty() {
                break;
            }
            // The one that looks for drives may just have started another.
            for worker in workers {
                let _ = worker.join();
            }
        }
        self.slots.write().unwrap_or_else(PoisonError::into_inner).clear();
        self.log.line("the index is off");
    }

    fn slot(&self, letter: char) -> Option<Arc<Slot>> {
        let slots = self.slots.read().unwrap_or_else(PoisonError::into_inner);
        slots.iter().find(|slot| slot.letter == letter).cloned()
    }

    fn discover(self: &Arc<Self>) {
        for letter in volume::drives() {
            if self.stop.is_set() || self.slot(letter).is_some() {
                continue;
            }
            let slot = Arc::new(Slot::new(letter));
            let (engine, its_slot) = (self.clone(), slot.clone());
            let worker = thread::Builder::new()
                .name(format!("index {letter}:"))
                .spawn(move || engine.worker(&its_slot));
            match worker {
                Ok(handle) => {
                    self.slots.write().unwrap_or_else(PoisonError::into_inner).push(slot);
                    self.keep(handle);
                }
                // No slot was added, so the next discovery pass tries this drive again.
                Err(e) => self.log.line(&format!("can't start the index of {letter}: {e}")),
            }
        }
    }

    /// Deletes the snapshots of drives that are not in the PC any more: they hold every name that was on them.
    fn forget_absent_drives(&self) {
        self.delete_snapshots(|letter, _| self.slot(letter).is_none());
    }

    /// Deletes the snapshots that `unwanted` picks by their drive's letter and their file name.
    fn delete_snapshots(&self, unwanted: impl Fn(char, &str) -> bool) {
        for file in fs::read_dir(&self.data).into_iter().flatten().flatten() {
            let name = file.file_name();
            let Some(name) = name.to_str() else { continue };
            // 0123456789ABCDEF-C.idx, or .tmp when it was cut short.
            let letter = name
                .rsplit_once('.')
                .filter(|(_, extension)| matches!(*extension, "idx" | "tmp"))
                .and_then(|(stem, _)| stem.chars().next_back());
            if letter.is_some_and(|letter| unwanted(letter, name))
                && let Err(e) = fs::remove_file(file.path())
            {
                self.log.line(&format!("couldn't delete an old snapshot: {e}"));
            }
        }
    }
}

#[cfg(test)]
impl Engine {
    /// Whether nothing holds the index of this drive.
    pub(crate) fn can_change(&self, letter: char) -> bool {
        self.slot(letter).is_some_and(|slot| slot.tree.try_write().is_ok())
    }
}

#[cfg(any(test, fuzzing))]
impl Engine {
    /// An engine that serves drives from the trees given, each with its volume's serial number, and follows
    /// nothing: its trees are always up to date.
    pub(crate) fn with_trees(trees: impl IntoIterator<Item = (char, u32, Tree)>) -> Arc<Engine> {
        Engine::with_accounts(trees, Accounts::none())
    }

    /// The same, with a switch for each of these accounts.
    pub(crate) fn with_accounts(trees: impl IntoIterator<Item = (char, u32, Tree)>, accounts: Accounts) -> Arc<Engine> {
        let mut engine = Engine::new(PathBuf::new(), accounts, Log::none());
        engine.running = Mutex::new(true);
        for (letter, serial, tree) in trees {
            let slot = Slot::new(letter);
            let stats = tree.stats();
            *slot.tree.write().unwrap_or_else(PoisonError::into_inner) = tree;
            slot.start_answering(serial);
            slot.caught_up(u64::MAX, 0);
            *slot.status() = DriveStatus {
                drive: format!("{letter}:"),
                state: DriveState::Ready,
                files: stats.files,
                folders: stats.folders,
                memory: stats.memory,
                ..Default::default()
            };
            engine
                .slots
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .push(Arc::new(slot));
        }
        Arc::new(engine)
    }
}
