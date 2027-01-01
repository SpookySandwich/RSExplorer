//! A selection is tied to one directory snapshot. Menu and marquee gestures
//! hold a cheap immutable snapshot. A mutation invalidates the byte count
//! regardless of whether it came from the keyboard, pointer or file watcher.
use crate::listing::Entry;
use std::{
    cell::OnceCell,
    collections::BTreeSet,
    ops::{Deref, DerefMut},
    rc::Rc,
};

#[derive(Clone, Default)]
pub(crate) struct Selected {
    indices: Rc<BTreeSet<usize>>,
    bytes: OnceCell<Option<u64>>,
    contains_directory: OnceCell<bool>,
    contains_member: OnceCell<bool>,
    provider_state: OnceCell<Option<u32>>,
}

impl Selected {
    /// Keep cursor and range anchor independent of the selected set. When
    /// only the order or a filter changed, the same records are in both
    /// snapshots. A disk refresh uses the original path identity instead.
    pub(super) fn remap<'a, K: std::hash::Hash + Eq + Copy>(
        &self,
        old: &'a [Entry],
        rows: &'a [Entry],
        marks: [Option<usize>; 2],
        grouping: &crate::listing::groups::Grouping,
        key: impl Fn(&'a Entry) -> K,
    ) -> (Self, [Option<usize>; 2]) {
        // A live folder typically has a keyboard cursor but no selection.
        // A file arriving elsewhere must not turn that into a scan of
        // every record. The offsets are valid only while both the identity
        // and the visibility of each marked row are unchanged.
        if self.is_empty()
            && marks.iter().flatten().all(|&i| {
                !grouping.is_hidden(i)
                    && old
                        .get(i)
                        .zip(rows.get(i))
                        .is_some_and(|(a, b)| key(a) == key(b))
            })
        {
            return (Self::default(), marks);
        }
        let targets = marks.map(|slot| slot.and_then(|i| old.get(i)).map(&key));
        let selected = if self.len() > 1 {
            self.iter()
                .filter_map(|&i| old.get(i))
                .map(&key)
                .collect::<std::collections::HashSet<_>>()
        } else {
            Default::default()
        };
        let single = self.first().and_then(|&i| old.get(i)).map(&key);
        let mut next = [None, None];
        let mut indices = Vec::with_capacity(self.len().min(rows.len()));
        for (i, item) in rows.iter().enumerate() {
            if grouping.is_hidden(i) {
                continue;
            }
            let current = key(item);
            if single == Some(current) || !selected.is_empty() && selected.contains(&current) {
                indices.push(i);
            }
            if targets[0] == Some(current) {
                next[0] = Some(i);
            }
            if targets[1] == Some(current) {
                next[1] = Some(i);
            }
        }
        (indices.into_iter().collect(), next)
    }

    pub(crate) fn snapshot(&self) -> Rc<BTreeSet<usize>> {
        self.indices.clone()
    }

    pub(crate) fn unchanged(&self, snapshot: &Rc<BTreeSet<usize>>) -> bool {
        Rc::ptr_eq(&self.indices, snapshot)
    }

    pub(crate) fn contains_directory(&self, entries: &[Entry]) -> bool {
        *self.contains_directory.get_or_init(|| {
            self.iter()
                .any(|&index| entries.get(index).is_none_or(|entry| entry.is_dir))
        })
    }
    /// Whether any of it is inside a compressed folder.
    pub(crate) fn contains_member(&self, entries: &[Entry]) -> bool {
        *self.contains_member.get_or_init(|| {
            self.iter()
                .any(|&index| entries.get(index).is_some_and(|e| e.archive().is_some()))
        })
    }
    /// Shell properties arrive independently of selection. Cache a unanimous
    /// answer or a known mismatch, never an unanswered property. An offscreen
    /// item with no data must not inherit another item's availability.
    pub(crate) fn common_provider_state(&self, entries: &[Entry]) -> Option<u32> {
        if let Some(result) = self.provider_state.get() {
            return *result;
        }
        let mut common = None;
        for &i in self.iter() {
            let state = entries.get(i)?.sync_state()?;
            if common.is_some_and(|s| s != state) {
                common = None;
                break;
            }
            common = Some(state);
        }
        *self.provider_state.get_or_init(|| common)
    }

    pub(crate) fn file_bytes(&self, entries: &[Entry]) -> Option<u64> {
        *self.bytes.get_or_init(|| {
            if self.is_empty() {
                return None;
            }
            self.iter().try_fold(0u64, |total, &index| {
                total.checked_add(entries.get(index).filter(|item| !item.is_dir)?.size?)
            })
        })
    }
}

impl From<BTreeSet<usize>> for Selected {
    fn from(set: BTreeSet<usize>) -> Self {
        Self {
            indices: Rc::new(set),
            ..Default::default()
        }
    }
}

impl FromIterator<usize> for Selected {
    fn from_iter<T: IntoIterator<Item = usize>>(iter: T) -> Self {
        Self::from(BTreeSet::from_iter(iter))
    }
}

impl Deref for Selected {
    type Target = BTreeSet<usize>;
    fn deref(&self) -> &Self::Target {
        &self.indices
    }
}

impl DerefMut for Selected {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.bytes.take();
        self.contains_directory.take();
        self.contains_member.take();
        self.provider_state.take();
        Rc::make_mut(&mut self.indices)
    }
}
