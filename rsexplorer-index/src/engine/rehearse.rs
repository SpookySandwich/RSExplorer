//! An index that follows a folder instead of a drive, so that everything but reading the drive itself can be tried
//! without an administrator's rights.

use super::stop::question_bit;
use super::{Accounts, Engine, Log, Slot, ms};
use crate::proto::DriveState;
use crate::tree::{ROOT, RecordState};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

impl Engine {
    /// How many searches its drives were asked for.
    pub(crate) fn searches(&self) -> u64 {
        let slots = self.slots.read().unwrap_or_else(PoisonError::into_inner);
        slots.iter().map(|slot| slot.asked.load(Ordering::SeqCst)).sum()
    }

    /// An engine with one drive that holds what `read` says. It is read when the engine starts, and again for every
    /// search in place of the change journal.
    pub(crate) fn rehearse(
        letter: char,
        serial: u32,
        read: impl Fn() -> Vec<(u32, RecordState)> + Send + 'static,
    ) -> Arc<Engine> {
        let engine = Arc::new(Engine::new(PathBuf::new(), Accounts::none(), Log::none()));
        let slot = Arc::new(Slot::new(letter));
        engine
            .slots
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push(slot.clone());
        let its_engine = engine.clone();
        engine.keep(thread::spawn(move || {
            let engine = its_engine;
            let started = Instant::now();
            let mut known = HashSet::new();
            let root = RecordState {
                seq: crate::tree::ROOT_SEQ,
                dir: true,
                ..RecordState::default()
            };
            slot.tree
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .set_record(ROOT, &root);
            while !engine.stop.is_set() {
                let question = slot.asked.load(Ordering::SeqCst);
                let now = read();
                let numbers: HashSet<u32> = now.iter().map(|(n, _)| *n).collect();
                {
                    let mut tree = slot.tree.write().unwrap_or_else(PoisonError::into_inner);
                    for (n, state) in now {
                        tree.set_record(n, &state);
                    }
                    for gone in known.difference(&numbers) {
                        tree.remove_record(*gone);
                    }
                }
                known = numbers;
                slot.caught_up(question, 0);
                if slot.following().serial.is_none() {
                    let mut status = slot.status();
                    status.state = DriveState::Ready;
                    status.built_in = ms(started);
                    drop(status);
                    slot.start_answering(serial);
                }
                engine.stop.wait_poke(question_bit(letter), Duration::from_secs(60));
            }
        }));
        engine
    }
}
