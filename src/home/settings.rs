//! Derive a tab's navigable rows from the shared Home feed. Sort and
//! selection operate on indices so tabs never copy the underlying files.
use super::{HomeContents, HomeList, Kind, Part};
use crate::page::items::Selection;
use std::collections::HashMap;

#[derive(Clone, Copy)]
pub(crate) struct Settings {
    pub(super) list: HomeList,
    pub(super) collapsed: bool,
    pub(super) files_collapsed: bool,
    pub(super) filter: Option<Kind>,
    pub(super) order_by_name: bool,
    pub(super) descending: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            list: HomeList::Recent,
            collapsed: false,
            files_collapsed: false,
            filter: None,
            order_by_name: false,
            descending: true,
        }
    }
}

impl Settings {
    pub(super) fn rows(self, contents: &HomeContents) -> Vec<Part> {
        let files = &contents.files;
        let mut visible = Vec::new();
        if !self.collapsed {
            visible.extend((0..contents.pins.len()).map(Part::Pin));
        }
        if self.files_collapsed {
            return visible;
        }
        let mut ids: Vec<_> = (0..files.len())
            .filter(|&i| {
                self.list.matches(&files[i])
                    && self
                        .filter
                        .is_none_or(|k| k == Kind::of(files[i].display_path()))
            })
            .collect();
        if self.order_by_name {
            crate::listing::sort_text(
                &mut ids,
                files.iter().map(|f| f.name.as_str()),
                self.descending,
            );
        } else {
            ids.sort_by(|&i, &j| {
                let order = files[i].accessed.cmp(&files[j].accessed);
                if self.descending {
                    order.reverse()
                } else {
                    order
                }
            });
        }
        visible.extend(ids.into_iter().map(Part::File));
        visible
    }
}

/// During a multi-selection refresh, make a single reverse index instead
/// of searching the new list for each selected file. Single selections
/// (and empty pages) keep the allocation-free lookup.
pub(super) fn follow(
    selection: &mut Selection,
    old: &[Part],
    before: &HomeContents,
    new: &[Part],
    after: &HomeContents,
) {
    // Shell identifiers include opaque URLs. Compare exact text instead
    // of normalizing separators as if every identity were a local path.
    let identity = |i: usize| new[i].resolve(after).map(|item| item.place.as_os_str());
    let positions = (selection.selected.len() > 1).then(|| {
        (0..new.len())
            .rev()
            .filter_map(|i| Some((identity(i)?, i)))
            .collect::<HashMap<_, _>>()
    });
    selection.remap(|i| {
        let key = old.get(i)?.resolve(before)?.place.as_os_str();
        match &positions {
            Some(index) => index.get(key).copied(),
            None => (0..new.len()).find(|&n| identity(n) == Some(key)),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::home::HomeItem;
    fn sample(name: &str) -> HomeItem {
        HomeItem {
            name: name.to_owned().into(),
            place: name.into(),
            ..Default::default()
        }
    }

    #[test]
    fn name_order_uses_the_folder_comparator_without_moving_pins() {
        let data = HomeContents {
            pins: vec![sample("Top")].into(),
            files: vec![
                sample("photo 10.jpg"),
                sample("photo 2.jpg"),
                sample("photo 1.png"),
                sample("photo 0.txt"),
            ]
            .into(),
        };
        let mut view = Settings {
            order_by_name: true,
            descending: false,
            filter: Some(Kind::Pictures),
            ..Default::default()
        };
        let first = view.rows(&data);
        assert_eq!(
            first,
            vec![Part::Pin(0), Part::File(2), Part::File(1), Part::File(0)]
        );
        view.descending = true;
        view.collapsed = true;
        let reversed = view.rows(&data);
        assert_eq!(reversed, vec![Part::File(0), Part::File(1), Part::File(2)]);
        let mut selection = Selection::default();
        selection.select(0, false, false, false);
        selection.select(1, true, false, false);
        selection.select(3, true, false, false);
        follow(&mut selection, &first, &data, &reversed, &data);
        assert_eq!(
            selection.selected.iter().copied().collect::<Vec<_>>(),
            [0, 2]
        );
        assert_eq!(selection.cursor, Some(0));
    }

    #[test]
    fn a_shell_identity_is_not_an_equivalent_filesystem_spelling() {
        let data = HomeContents {
            files: vec![
                sample("https://example.invalid/a//b"),
                sample("https://example.invalid/a/b"),
            ]
            .into(),
            ..Default::default()
        };
        let rows = [Part::File(0), Part::File(1)];
        let mut selection = Selection::default();
        selection.select(0, false, false, false);
        follow(&mut selection, &rows, &data, &rows[1..], &data);
        assert!(selection.selected.is_empty());
        selection.select(0, false, false, false);
        selection.select(1, true, false, false);
        follow(&mut selection, &rows, &data, &rows[1..], &data);
        assert_eq!(selection.selected.len(), 1);
        assert_eq!(selection.cursor, Some(0));
    }
}
