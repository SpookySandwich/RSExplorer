//! The service's stop signal, which wakes sleeping threads, and the pokes that a drive's journal watcher and the
//! searches of that drive send.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

/// The state of a `Stop`: whether it is set, and who has poked.
#[derive(Debug, Default)]
struct StopState {
    stopped: bool,
    /// Two bits for each drive letter: one set by that drive's watcher (`poke_bit`), one by its searches
    /// (`question_bit`).
    pokes: u64,
}

/// The part of `Stop` shared with threads that wake a sleeper, such as a drive's journal watcher.
#[derive(Debug, Default)]
pub(crate) struct StopShared {
    state: Mutex<StopState>,
    wake: Condvar,
}

/// Why `StopShared::wait_poke` returned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Woken {
    Stopped,
    /// By these of the bits waited for.
    Poked(u64),
    TimedOut,
}

/// The bit a drive's watcher pokes. It is 0 for a non-letter, which has no watcher.
pub(super) fn poke_bit(letter: char) -> u64 {
    let letter = letter.to_ascii_uppercase();
    if letter.is_ascii_uppercase() {
        1 << (letter as u8 - b'A')
    } else {
        0
    }
}

/// The bit a search pokes when it needs the drive's index to be up to date.
pub(super) fn question_bit(letter: char) -> u64 {
    poke_bit(letter) << 32
}

impl StopShared {
    pub(crate) fn set(&self) {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).stopped = true;
        self.wake.notify_all();
    }

    /// As it was before anything was set or poked, for workers that start again.
    pub(super) fn reset(&self) {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = StopState::default();
    }

    pub(crate) fn is_set(&self) -> bool {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).stopped
    }

    /// Sleeps up to `time`. True if the signal was set meanwhile.
    pub(crate) fn sleep(&self, time: Duration) -> bool {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        self.wake
            .wait_timeout_while(state, time, |s| !s.stopped)
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .stopped
    }

    pub(crate) fn wait(&self) {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        drop(
            self.wake
                .wait_while(state, |s| !s.stopped)
                .unwrap_or_else(PoisonError::into_inner),
        );
    }

    /// Sets `bit` and wakes any waiter. A poke made before the wait begins is kept.
    pub(super) fn poke(&self, bit: u64) {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).pokes |= bit;
        self.wake.notify_all();
    }

    pub(super) fn clear_poke(&self, bit: u64) {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).pokes &= !bit;
    }

    /// Sleeps until the signal is set, one of `bits` is poked (and cleared), or `time` has passed.
    /// Another drive's poke doesn't end the wait.
    pub(super) fn wait_poke(&self, bits: u64, time: Duration) -> Woken {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let mut state = self
            .wake
            .wait_timeout_while(state, time, |s| !s.stopped && s.pokes & bits == 0)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
        if state.stopped {
            Woken::Stopped
        } else if state.pokes & bits != 0 {
            let poked = state.pokes & bits;
            state.pokes &= !bits;
            Woken::Poked(poked)
        } else {
            Woken::TimedOut
        }
    }
}

/// A stop signal that sleeping threads wake up for.
#[derive(Debug, Default)]
pub(crate) struct Stop {
    shared: Arc<StopShared>,
}

impl Stop {
    /// The shared part, for another thread to poke a sleeper.
    pub(super) fn shared(&self) -> Arc<StopShared> {
        self.shared.clone()
    }
}

impl std::ops::Deref for Stop {
    type Target = StopShared;
    fn deref(&self) -> &StopShared {
        &self.shared
    }
}
