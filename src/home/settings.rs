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
