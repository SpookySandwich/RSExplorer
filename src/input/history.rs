//! A run of typing or backspacing is one undo step. A completion preview has its
//! own lifetime: browsing it and pressing Escape leaves both undo stacks intact.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use super::Snapshot;

const HISTORY_LIMIT: usize = 64;
const GROUP_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Sequence {
    Typing,
    Backspace,
    Delete,
}

#[derive(Default)]
pub(super) struct History {
    undo: VecDeque<Snapshot>,
    redo: Vec<Snapshot>,
    preview: Option<Snapshot>,
    group: Option<(Sequence, Instant, usize)>,
}

impl History {
    pub(super) fn pause(&mut self) {
        self.group = None;
    }

    pub(super) fn begin_preview(&mut self, current: &Snapshot) {
        self.accept_preview(current);
        self.pause();
        self.preview = Some(current.clone());
    }

    pub(super) fn cancel_preview(&mut self) -> Option<Snapshot> {
        self.preview.take()
    }

    fn accept_preview(&mut self, current: &Snapshot) {
        if let Some(previous) = self.preview.take()
            && previous.content != current.content
        {
            self.push(previous);
        }
    }

    fn push(&mut self, state: Snapshot) {
        if self.undo.len() == HISTORY_LIMIT {
            self.undo.pop_front();
        }
        self.undo.push_back(state);
        self.redo.clear();
    }

    pub(super) fn record(&mut self, before: Snapshot, after: &Snapshot, kind: Option<Sequence>) {
        self.accept_preview(&before);
        if before.content == after.content {
            self.pause();
            return;
        }
        let continuing = self.group.is_some_and(|(previous, time, caret)| {
            Some(previous) == kind
                && time.elapsed() < GROUP_INTERVAL
                && before.selection.range() == (caret..caret)
        });
        if !continuing {
            self.push(before);
        }
        self.group = kind.map(|kind| (kind, Instant::now(), after.selection.caret));
    }

    pub(super) fn can_undo(&self, current: &Snapshot) -> bool {
        !self.undo.is_empty()
            || self
                .preview
                .as_ref()
                .is_some_and(|value| value.content != current.content)
    }

    pub(super) fn can_redo(&self) -> bool {
        self.preview.is_none() && !self.redo.is_empty()
    }

    pub(super) fn restore(&mut self, undo: bool, current: &mut Snapshot) -> bool {
        self.pause();
        self.accept_preview(current);
        if undo && let Some(state) = self.undo.pop_back() {
            self.redo.push(std::mem::replace(current, state));
            true
        } else if !undo && let Some(state) = self.redo.pop() {
            self.undo.push_back(std::mem::replace(current, state));
            true
        } else {
            false
        }
    }
}
