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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::Record;
    use std::path::PathBuf;

    fn path(name: &str) -> PathBuf {
        Path::new(r"C:\folder").join(name)
    }
    fn rows(names: &str) -> Vec<Entry> {
        names
            .split(' ')
            .map(|name| Record::file(path(name), false, None, None, false))
            .collect()
    }
    /// The order on screen after these changes, from the one before and the sorted listing.
    fn shown(before: &str, changes: Vec<Change>, sorted: &str) -> String {
        let mut entries = rows(sorted);
        let kept = Kept {
            rows: Arc::new(rows(before)),
            changes,
        };
        let moved = kept.arrange(&mut entries);
        let names: Vec<_> = entries.iter().map(|entry| entry.name()).collect();
        assert_eq!(moved, names.join(" ") != sorted);
        names.join(" ")
    }

    /// As recorded from Explorer.
    #[test]
    fn changes_leave_the_rest_where_it_is() {
        let added = |name| Change::Added(path(name));
        let removed = |name| Change::Removed(path(name));
        let renamed = |old, new| Change::Renamed(path(old), path(new));
        assert_eq!(shown("c f k", vec![added("d")], "c d f k"), "c f k d");
        assert_eq!(
            shown("c f", vec![added("z"), added("e"), added("a")], "a c e f z"),
            "c f z e a"
        );
        assert_eq!(shown("a f k", vec![renamed("f", "y")], "a k y"), "a y k");
        assert_eq!(
            shown("a k t", vec![removed("k"), added("k")], "a k t"),
            "a t k"
        );
        // Written beside and then renamed over, as editors save.
        let saved = vec![added("~"), removed("c"), renamed("~", "c")];
        assert_eq!(shown("a c f", saved, "a c f"), "a f c");
        // Replaced in one step, without and with the old one kept.
        let replaced = |kept| {
            vec![
                added("~"),
                renamed("c", kept),
                renamed("~", "c"),
                removed("c~RF"),
            ]
        };
        assert_eq!(shown("a c f", replaced("c~RF"), "a c f"), "a c f");
        assert_eq!(
            shown("a c f", replaced("c.bak"), "a c c.bak f"),
            "a c.bak f c"
        );
        // Two that change names by way of a third.
        let swapped = vec![renamed("a", "t"), renamed("b", "a"), renamed("t", "b")];
        assert_eq!(shown("a b c", swapped, "a b c"), "a c b");
        // A listing can be ahead of the news of it.
        assert_eq!(shown("a c b", vec![added("b")], "a b c"), "a c b");
        // Changes nobody told of.
        assert_eq!(shown("b d", vec![], "a b c d"), "b d a c");
        assert_eq!(shown("a b", vec![], "a b c"), "a b c");
    }

    /// As recorded from Explorer: a new file, a new name and new contents leave several chosen
    /// items alone, and one that goes lets go of them all.
    #[test]
    fn only_a_loss_counts_as_one() {
        let lost = |before: &str, now: &str, changes: &[Change]| {
            any_left(&rows(before), &rows(now), changes)
        };
        assert!(!lost("a b", "a b", &[]));
        assert!(!lost("a b", "a b c", &[Change::Added(path("c"))]));
        assert!(!lost(
            "a b",
            "a z",
            &[Change::Renamed(path("b"), path("z"))]
        ));
        assert!(lost("a b c", "a c", &[Change::Removed(path("b"))]));
        // Windows drops the names when too much happens at once.
        assert!(lost("a b c", "a c", &[]));
    }

    /// The folder itself has another name by now: what is in it was not deleted.
    #[test]
    fn a_folder_out_of_reach_keeps_what_was_not_deleted() {
        let left = |changes: &[Change]| {
            let rows = without_removed(&rows("a b c"), changes);
            rows.iter()
                .map(|entry| entry.name())
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(left(&[Change::Added(path("d"))]), "a b c");
        assert_eq!(left(&[Change::Removed(path("b"))]), "a c");
        assert_eq!(
            left(&["a", "b", "c"].map(|name| Change::Removed(path(name)))),
            ""
        );
    }

    #[test]
    fn a_selection_follows_the_last_of_several_names() {
        let changes = [
            Change::Renamed(path("a"), path("b")),
            Change::Renamed(path("b"), path("c")),
            Change::Renamed(path("~"), path("saved")),
        ];
        let names = renamed(&changes, |name| name == path("saved"));
        assert_eq!(names.len(), 1);
        assert_eq!(names[path("c").as_path()], path("a").as_path());
    }
}
