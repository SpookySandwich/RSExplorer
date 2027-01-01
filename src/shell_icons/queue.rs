//! Only the latest requested rows of each window can run ahead of its
//! paint loop. Small requests (title, rail, menus) get the next free batch.
//! A second window never relies on the first one painting to make progress.
use super::{BATCH_LIMIT, IconKey};
use std::collections::VecDeque;

pub(super) const AHEAD: usize = BATCH_LIMIT * 4;

struct Set<Client> {
    client: Client,
    files: bool,
    keys: VecDeque<IconKey>,
}

pub(super) struct Queue<Client> {
    visible: VecDeque<Set<Client>>,
    ahead: VecDeque<(Client, VecDeque<IconKey>)>,
}
impl<Client> Default for Queue<Client> {
    fn default() -> Self {
        Self {
            visible: VecDeque::new(),
            ahead: VecDeque::new(),
        }
    }
}

impl<Client: Eq + Copy> Queue<Client> {
    pub fn request(&mut self, client: Client, files: bool, missing: Vec<IconKey>) {
        if !files && missing.is_empty() {
            return;
        }
        if let Some(i) = self
            .visible
            .iter()
            .position(|q| q.client == client && q.files == files)
        {
            if files {
                // Retain the window's position in the round robin.
                if missing.is_empty() {
                    self.visible.remove(i);
                } else {
                    self.visible[i].keys = missing.into();
                }
            } else {
                let set = &mut self.visible[i].keys;
                for key in missing {
                    if set.len() >= AHEAD {
                        break;
                    }
                    if !set.contains(&key) {
                        set.push_back(key);
                    }
                }
            }
            return;
        }
        if missing.is_empty() {
            return;
        }
        let entry = Set {
            client,
            files,
            keys: missing.into(),
        };
        if files {
            self.visible.push_back(entry);
        } else {
            self.visible.push_front(entry);
        }
    }

    pub fn next(
        &mut self,
        mut ready: impl FnMut(&IconKey) -> bool,
        mut wake: impl FnMut(Client),
    ) -> Option<(Client, Vec<IconKey>)> {
        while let Some(mut set) = self.visible.pop_front() {
            let owner = set.client;
            let mut batch = Vec::with_capacity(BATCH_LIMIT.min(set.keys.len()));
            while batch.len() < BATCH_LIMIT
                && let Some(key) = set.keys.pop_front()
            {
                if !ready(&key) {
                    batch.push(key);
                }
            }
            if !set.keys.is_empty() {
                self.visible.push_back(set);
            }
            if !batch.is_empty() {
                return Some((owner, batch));
            }
            // A shared icon may have arrived with some other window's job.
            wake(owner);
        }
        None
    }

    /// Only run speculative reads when all windows have their visible work.
    /// A small batch bounds how long the next real request can be blocked.
    pub fn anticipate(&mut self, owner: Client, keys: Vec<IconKey>) {
        self.ahead.retain(|(client, _)| *client != owner);
        if !keys.is_empty() {
            self.ahead.push_back((owner, keys.into()));
        }
    }

    pub fn next_ahead(
        &mut self,
        mut ready: impl FnMut(&IconKey) -> bool,
    ) -> Option<(Client, Vec<IconKey>)> {
        if !self.visible.is_empty() {
            return None;
        }
        while let Some((client, mut set)) = self.ahead.pop_front() {
            let mut batch = Vec::new();
            while batch.len() < 8
                && let Some(key) = set.pop_front()
            {
                if !ready(&key) {
                    batch.push(key);
                }
            }
            if !set.is_empty() {
                self.ahead.push_back((client, set));
            }
            if !batch.is_empty() {
                return Some((client, batch));
            }
        }
        None
    }

    pub fn cancel(&mut self, client: Client) {
        self.visible.retain(|set| set.client != client);
        self.ahead.retain(|(owner, _)| *owner != client);
    }
}
