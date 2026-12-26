//! The history owns bounded bookmarks, never a snapshot of the folder or a live scroll handle.
//! A row number is only a hint. A reload may have reordered the files or replaced an item.
use super::Selected;
use crate::{
    folder_views::flow::Focus,
    listing::{SortColumn, groups::Grouping, paths},
};
use gpui::{Pixels, Point, ScrollHandle};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

const MAX_ROWS: usize = 256;
const MAX_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Identity<'a> {
    Path(paths::Key<'a>),
    Shell(&'a [u8]),
}
impl<'a> From<&'a Path> for Identity<'a> {
    fn from(path: &'a Path) -> Self {
        Self::Path(paths::Key(path))
    }
}

enum Owned {
    Path(PathBuf),
    Shell(Box<[u8]>),
}
impl Owned {
    fn save(key: Identity<'_>, available: &mut usize) -> Option<Self> {
        let bytes = match key {
            Identity::Path(path) => path.0.as_os_str().len(),
            Identity::Shell(id) => id.len(),
        };
        *available = available.checked_sub(bytes)?;
        Some(match key {
            Identity::Path(path) => Self::Path(path.0.to_owned()),
            Identity::Shell(id) => Self::Shell(id.into()),
        })
    }
    fn identity(&self) -> Identity<'_> {
        match self {
            Self::Path(path) => path.as_path().into(),
            Self::Shell(id) => Identity::Shell(id),
        }
    }
}
struct Mark {
    row: usize,
    key: Owned,
    selected: bool,
    cursor: bool,
    anchor: bool,
}

/// A numeric field or group index is only valid until the next listing.
/// A heading can move when a new bucket is inserted ahead of it. Status
/// columns also come and go depending on the current provider.
#[derive(Default)]
pub(crate) enum Bookmark<F> {
    #[default]
    Row,
    Field(F),
    Heading {
        label: Arc<str>,
        selected: bool,
    },
}

impl<F: PartialEq> Bookmark<F> {
    pub fn save(focus: Focus, groups: &Grouping, mut columns: impl Iterator<Item = F>) -> Self {
        if let Some(index) = focus.heading
            && let Some(group) = groups.groups.get(index)
        {
            return Self::Heading {
                label: group.label.clone(),
                selected: focus.selected,
            };
        }
        if focus.column > 0
            && let Some(key) = columns.nth(focus.column)
        {
            return Self::Field(key);
        }
        Self::Row
    }

    pub fn resolve(
        &self,
        groups: &Grouping,
        cursor: Option<usize>,
        mut columns: impl Iterator<Item = F>,
    ) -> Focus {
        match self {
            Self::Field(key) if cursor.is_some() => Focus {
                column: columns.position(|field| field == *key).unwrap_or_default(),
                ..Focus::default()
            },
            Self::Heading { label, selected } if cursor.is_none() => groups
                .groups
                .iter()
                .position(|g| g.label == *label)
                .map(|index| Focus::group(index, *selected && groups.collapsed.contains(label)))
                .unwrap_or_default(),
            _ => Focus::default(),
        }
    }
}

pub(crate) struct Position<F = SortColumn> {
    marks: Vec<Mark>,
    pub focus: Bookmark<F>,
    folds: Option<(SortColumn, Vec<Arc<str>>)>,
    pub offset: Point<Pixels>,
    pub across: Point<Pixels>,
    pub reveal: bool,
}
#[derive(Default)]
pub(crate) struct Restored {
    pub selected: Selected,
    pub cursor: Option<usize>,
    pub anchor: Option<usize>,
}
impl Restored {
    fn add(&mut self, index: usize, mark: &Mark) {
        if mark.selected {
            self.selected.insert(index);
        }
        if mark.cursor {
            self.cursor = Some(index);
        }
        if mark.anchor {
            self.anchor = Some(index);
        }
    }
}
impl<F> Default for Position<F> {
    fn default() -> Self {
        Self {
            marks: Vec::new(),
            focus: Bookmark::Row,
            folds: None,
            offset: Default::default(),
            across: Default::default(),
            reveal: false,
        }
    }
}

impl<F> Position<F> {
    pub fn save_folds(&mut self, grouping: &Grouping) {
        let Some(by) = grouping.by else {
            return;
        };
        let folded = &grouping.collapsed;
        if folded.len() <= MAX_ROWS
            && folded.iter().map(|label| label.len()).sum::<usize>() <= MAX_BYTES
        {
            self.folds = Some((by.column, folded.iter().cloned().collect()));
        }
    }

    pub fn restore_folds(&self, grouping: &mut Grouping) {
        if let Some((key, labels)) = &self.folds
            && grouping.by.is_some_and(|by| by.column == *key)
        {
            grouping.collapsed = labels.iter().cloned().collect();
            grouping.retain_folds();
        }
    }

    pub fn capture<'a>(
        selected: &Selected,
        cursor: Option<usize>,
        anchor: Option<usize>,
        scroll: &ScrollHandle,
        item: impl Fn(usize) -> Option<Identity<'a>>,
    ) -> Self {
        let mut available = MAX_BYTES;
        let mut marks = Vec::new();
        let mut save = |row, selected, cursor, anchor| {
            marks.push(Mark {
                row,
                selected,
                cursor,
                anchor,
                key: Owned::save(item(row)?, &mut available)?,
            });
            Some(())
        };
        // If a bulk selection exceeds either budget, remember focus but no partial set.
        let retain = selected.len() <= MAX_ROWS
            && selected
                .iter()
                .all(|&i| save(i, true, cursor == Some(i), anchor == Some(i)).is_some());
        if !retain {
            marks = Vec::new();
            let mut remaining = MAX_BYTES;
            if let Some(row) = cursor
                && let Some(key) = item(row).and_then(|id| Owned::save(id, &mut remaining))
            {
                marks.push(Mark {
                    row,
                    key,
                    selected: false,
                    cursor: true,
                    anchor: false,
                });
            }
        } else {
            if let Some(i) = cursor.filter(|i| !selected.contains(i)) {
                save(i, false, true, anchor == Some(i));
            }
            if let Some(i) = anchor.filter(|i| cursor != Some(*i) && !selected.contains(i)) {
                save(i, false, false, true);
            }
        }
        Self {
            marks,
            offset: scroll.offset(),
            reveal: cursor.is_some(),
            ..Self::default()
        }
    }
    /// The item a place is reached from, which is selected there.
    pub fn on(path: &Path) -> Self {
        let mut available = MAX_BYTES;
        let mark = Owned::save(path.into(), &mut available).map(|key| Mark {
            row: 0,
            key,
            selected: true,
            cursor: true,
            anchor: true,
        });
        Self {
            marks: mark.into_iter().collect(),
            reveal: true,
            ..Self::default()
        }
    }
    pub fn restore<'a>(
        &self,
        len: usize,
        item: impl Fn(usize) -> Option<Identity<'a>>,
    ) -> Restored {
        let mut result = Restored::default();
        let mut missing = HashMap::new();
        for mark in &self.marks {
            let key = mark.key.identity();
            if mark.row < len && item(mark.row) == Some(key) {
                result.add(mark.row, mark);
            } else {
                missing.insert(key, mark);
            }
        }
        if !missing.is_empty() {
            for i in 0..len {
                if let Some(key) = item(i)
                    && let Some(mark) = missing.remove(&key)
                {
                    result.add(i, mark);
                    if missing.is_empty() {
                        break;
                    }
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_disk_a_tab_was_on_is_selected_where_it_is_listed() {
        let disks = [Path::new(r"C:\"), Path::new(r"D:\")];
        let position = Position::<usize>::on(Path::new(r"d:\"));
        let restored = position.restore(2, |i| Some(disks[i].into()));
        assert_eq!(restored.cursor, Some(1));
        assert!(restored.selected.contains(&1) && restored.selected.len() == 1);
    }
    #[test]
    fn tracks_fields_across_removal_and_reorder_only_for_a_surviving_cursor() {
        let groups = Grouping::default();
        let saved = Bookmark::save(
            Focus {
                column: 2,
                ..Default::default()
            },
            &groups,
            [1, 2, 3, 4].into_iter(),
        );
        assert_eq!(
            saved
                .resolve(&groups, Some(3), [1, 3, 2].into_iter())
                .column,
            1
        );
        assert_eq!(
            saved.resolve(&groups, None, [1, 3, 2].into_iter()).column,
            0
        );
        assert_eq!(
            saved
                .resolve(&groups, Some(2), [1, 2, 4].into_iter())
                .column,
            0
        );
    }
    #[test]
    fn restores_collapsed_headings_by_label_for_the_same_grouping_property() {
        use crate::listing::{SortSpec, groups::Group};
        let mut groups = Grouping {
            by: Some(SortSpec {
                column: SortColumn::Kind,
                descending: false,
            }),
            ..Grouping::default()
        };
        let group = |name: &str, i| Group {
            label: name.into(),
            items: i..i + 1,
        };
        groups.replace(vec![group("Pictures", 0), group("Text", 1)].into());
        groups.collapsed.insert("Text".into());
        let mut p = Position::<usize> {
            focus: Bookmark::save(Focus::group(1, true), &groups, 0..3),
            ..Default::default()
        };
        p.save_folds(&groups);
        groups.collapsed.clear();
        groups.replace(vec![group("Folders", 0), group("Pictures", 1), group("Text", 2)].into());
        p.restore_folds(&mut groups);
        assert!(groups.is_hidden(2));
        assert_eq!(p.focus.resolve(&groups, None, 0..3), Focus::group(2, true));
        assert!(!groups.is_hidden(1));
        groups.collapsed.clear();
        groups.by.as_mut().unwrap().column = SortColumn::Name;
        p.restore_folds(&mut groups);
        assert!(!groups.is_hidden(2));
        groups.replace(vec![group("Pictures", 0)].into());
        assert_eq!(p.focus.resolve(&groups, None, 0..3), Focus::default());
    }
    fn id(path: &str) -> Identity<'_> {
        Path::new(path).into()
    }
    #[test]
    fn history_rejoins_by_identity_after_insertions_deletions_and_sort() {
        let old = [r"C:\a\a", r"C:\b\a", r"C:\b\c", r"C:\b\d"];
        let new = [
            r"C:\b\A",
            r"C:\b\d",
            r"C:\b\other",
            r"\\?\C:\b\a",
            r"C:\a\a",
        ];
        let selected: Selected = [1, 2, 3].into_iter().collect();
        let pos =
            Position::<usize>::capture(&selected, Some(0), Some(3), &ScrollHandle::new(), |i| {
                Some(id(old[i]))
            });
        let next = pos.restore(new.len(), |i| Some(id(new[i])));
        assert_eq!(next.selected.iter().copied().collect::<Vec<_>>(), [1, 3]);
        assert_eq!((next.cursor, next.anchor), (Some(4), Some(1)));
        let smaller = pos.restore(1, |i| Some(id(new[i])));
        assert!(smaller.selected.is_empty());
        assert_eq!((smaller.cursor, smaller.anchor), (None, None));
    }
    #[test]
    fn bulk_selection_is_never_silently_truncated() {
        let long = "x".repeat(190);
        for count in [MAX_ROWS + 1, 200] {
            let selected: Selected = (0..count).collect();
            let pos = Position::<usize>::capture(
                &selected,
                Some(21),
                Some(0),
                &ScrollHandle::new(),
                |_| Some(id(&long)),
            );
            assert_eq!(pos.marks.len(), 1);
            let next = pos.restore(count, |_| Some(id(&long)));
            assert!(next.selected.is_empty());
            assert_eq!(next.cursor, Some(21));
            assert_eq!(next.anchor, None);
        }
    }
    #[test]
    fn shell_identity_is_independent_of_duplicate_visible_names() {
        let selected: Selected = [1].into_iter().collect();
        let bytes = [&[0, 1, 2][..], &[2, 1, 0][..]];
        let pos =
            Position::<usize>::capture(&selected, Some(1), Some(1), &ScrollHandle::new(), |i| {
                Some(Identity::Shell(bytes[i]))
            });
        let next = pos.restore(2, |i| Some(Identity::Shell(bytes[1 - i])));
        assert_eq!(next.selected.first(), Some(&0));
        assert_eq!((next.cursor, next.anchor), (Some(0), Some(0)));
    }
}
