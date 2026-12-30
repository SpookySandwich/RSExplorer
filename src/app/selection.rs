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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_focus_only_refresh_does_not_scan_the_listing() {
        use std::cell::Cell;
        let row = |name: &str| crate::listing::Record::file(name.into(), true, None, None, false);
        let mut entries = vec![row("other"); 100_000];
        entries[0] = row("first");
        let mut refreshed = entries.clone();
        refreshed[0] = row("first");
        let calls = Cell::new(0);
        let marks = [Some(0), None];
        let (selection, positions) =
            Selected::default().remap(&entries, &refreshed, marks, &Default::default(), |e| {
                calls.set(calls.get() + 1);
                e.path.as_path()
            });
        assert_eq!(positions, marks);
        assert!(selection.is_empty());
        assert!(calls.get() <= 2);
        refreshed.swap(0, 1000);
        let (_, moved) =
            Selected::default().remap(&entries, &refreshed, marks, &Default::default(), |e| {
                e.path.as_path()
            });
        assert_eq!(moved, [Some(1000), None]);
    }

    #[test]
    fn reordering_and_refresh_keep_distinct_anchor_and_cursor() {
        use std::sync::Arc;
        let item = |name: &str| crate::listing::Record::file(name.into(), true, None, None, false);
        let original = ["a", "b", "c", "d"].map(item);
        let selection: Selected = [0, 2, 3].into_iter().collect();
        let reordered = [
            original[2].clone(),
            original[1].clone(),
            original[0].clone(),
        ];
        let marks = [Some(1), Some(0)];
        let (first, positions) = selection.remap(
            &original,
            &reordered,
            marks,
            &Default::default(),
            Arc::as_ptr,
        );
        assert_eq!(positions, [Some(1), Some(2)]);
        assert_eq!(first.iter().copied().collect::<Vec<_>>(), vec![0, 2]);
        let refreshed = ["c", "b", "a"].map(item);
        let (second, again) =
            selection.remap(&original, &refreshed, marks, &Default::default(), |e| {
                e.path.as_path()
            });
        assert_eq!(positions, again);
        assert_eq!(*first, *second);
    }
    #[test]
    fn cloud_property_waits_for_every_item_and_tracks_the_selection() {
        let make =
            |provider| crate::listing::Record::file("row".into(), true, None, None, provider);
        let items = [make(true), make(true), make(true), make(false)];
        let mut selection: Selected = [0, 1].into_iter().collect();
        let answer = |i: usize, state| items[i].sync.as_ref().unwrap().set(state).unwrap();
        answer(0, 1);
        assert_eq!(selection.common_provider_state(&items), None);
        answer(1, 1);
        assert_eq!(selection.common_provider_state(&items), Some(1));
        let previous = selection.clone();
        answer(2, 2);
        selection.insert(2);
        assert_eq!(selection.common_provider_state(&items), None);
        assert_eq!(previous.common_provider_state(&items), Some(1));
        selection.retain(|&i| i == 2);
        assert_eq!(selection.common_provider_state(&items), Some(2));
        selection.insert(3);
        assert_eq!(selection.common_provider_state(&items), None);
        selection.clear();
        assert_eq!(selection.common_provider_state(&items), None);
    }

    #[test]
    fn snapshots_and_total_sizes_follow_selection_changes() {
        let items = [10, 20, 0]
            .into_iter()
            .map(|size| {
                Entry::new(crate::listing::Record {
                    details: Default::default(),
                    path: Default::default(),
                    kind: Default::default(),
                    suffix: Default::default(),
                    modified: None,
                    is_dir: size == 0,
                    size: Some(size),
                    sync: None,
                })
            })
            .collect::<Vec<_>>();
        let mut selected: Selected = [0, 1].into_iter().collect();
        let before = selected.snapshot();
        assert!(selected.unchanged(&before));
        assert_eq!(selected.file_bytes(&items), Some(30));
        assert!(!selected.contains_directory(&items));
        selected.insert(2);
        assert!(!selected.unchanged(&before));
        assert_eq!(before.len(), 2);
        assert_eq!(selected.file_bytes(&items), None);
        assert!(selected.contains_directory(&items));
        selected.retain(|i| *i == 0);
        assert_eq!(selected.file_bytes(&items), Some(10));
        selected.clear();
        assert_eq!(selected.file_bytes(&items), None);
    }
}
