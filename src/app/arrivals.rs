//! An open folder keeps its order while its files change, as File Explorer's does: what is new
//! goes to the end in the order it came, and what is renamed or written to stays where it is.
//! Only sorting, F5 and opening the folder again put everything in order.
use crate::{
    listing::{Entry, paths::Key},
    watch::Change,
};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
};

pub(super) struct Kept {
    /// The whole folder as it was last shown, before filters and groups.
    pub rows: Arc<Vec<Entry>>,
    pub changes: Vec<Change>,
}

impl Kept {
    /// Puts a sorted listing in the order of the list on screen. False if that is the same.
    pub fn arrange(&self, sorted: &mut Vec<Entry>) -> bool {
        let mut places: HashMap<Key, usize> = self
            .rows
            .iter()
            .enumerate()
            .map(|(place, entry)| (Key(&entry.path), place))
            .collect();
        // Some programs save by giving the old file another name for a moment. Explorer looks only
        // when that is over: a name nobody can find was never given.
        let present: HashSet<Key> = sorted.iter().map(|entry| Key(&entry.path)).collect();
        for (step, change) in self.changes.iter().enumerate() {
            let end = self.rows.len() + step;
            match change {
                Change::Added(path) => {
                    places.entry(Key(path)).or_insert(end);
                }
                Change::Removed(path) => {
                    places.remove(&Key(path));
                }
                Change::Renamed(old, new)
                    if present.contains(&Key(old)) && !present.contains(&Key(new)) => {}
                Change::Renamed(old, new) => {
                    let place = places.remove(&Key(old)).unwrap_or(end);
                    places.entry(Key(new)).or_insert(place);
                }
            }
        }
        // What nobody has announced comes last, sorted.
        let order: Vec<usize> = sorted
            .iter()
            .map(|entry| places.get(&Key(&entry.path)).copied().unwrap_or(usize::MAX))
            .collect();
        drop((places, present));
        if order.is_sorted() {
            return false;
        }
        let mut rows: Vec<_> = order.into_iter().zip(sorted.drain(..)).collect();
        rows.sort_by_key(|(place, _)| *place);
        sorted.extend(rows.into_iter().map(|(_, entry)| entry));
        true
    }
}

/// What each renamed item was called before, for the selection to follow it. A name that was
/// taken already belongs to the item that had it.
pub(super) fn renamed(changes: &[Change], known: impl Fn(&Path) -> bool) -> HashMap<&Path, &Path> {
    let mut names: HashMap<&Path, &Path> = HashMap::new();
    for change in changes {
        if let Change::Renamed(old, new) = change {
            let first = names.remove(old.as_path()).unwrap_or(old);
            names.insert(new, first);
        }
    }
    names.retain(|new, _| !known(new));
    names
}

/// Whether something that was in the folder is not there any more. A new name is no loss.
pub(super) fn any_left(before: &[Entry], now: &[Entry], changes: &[Change]) -> bool {
    let had: HashSet<Key> = before.iter().map(|entry| Key(&entry.path)).collect();
    let names = renamed(changes, |path| had.contains(&Key(path)));
    let kept: HashSet<Key> = now
        .iter()
        .map(|entry| entry.path.as_path())
        .map(|path| Key(names.get(path).copied().unwrap_or(path)))
        .collect();
    !had.is_subset(&kept)
}

/// The rows that were not said to be gone, for a folder that cannot be read again.
pub(super) fn without_removed(rows: &[Entry], changes: &[Change]) -> Vec<Entry> {
    let gone: HashSet<Key> = changes
        .iter()
        .filter_map(|change| match change {
            Change::Removed(path) => Some(Key(path)),
            _ => None,
        })
        .collect();
    rows.iter()
        .filter(|entry| !gone.contains(&Key(&entry.path)))
        .cloned()
        .collect()
}
