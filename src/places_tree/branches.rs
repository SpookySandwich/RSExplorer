//! Expansion is a property of a location in the tree. Several visible
//! locations can refer to a single cached directory listing.
use super::Rows;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Default)]
pub(super) struct Branches(HashMap<Arc<Path>, HashSet<PathBuf>>);

impl Branches {
    pub(super) fn has(&self, root: &Path, path: &Path) -> bool {
        self.0.get(root).is_some_and(|paths| paths.contains(path))
    }

    pub(super) fn anywhere(&self, path: &Path) -> bool {
        self.0.values().any(|paths| paths.contains(path))
    }

    pub(super) fn expand(&mut self, root: &Path, path: &Path) -> bool {
        if let Some(paths) = self.0.get_mut(root) {
            return paths.insert(path.into());
        }
        self.0.insert(root.into(), HashSet::from([path.into()]));
        true
    }

    pub(super) fn empty(&mut self, path: &Path) {
        self.0.retain(|_, open| {
            open.remove(path);
            !open.is_empty()
        });
    }

    pub(super) fn collapse(&mut self, root: &Path, path: &Path, rows: &Rows) {
        if root == path {
            self.0.remove(root);
            return;
        }
        let Some(open) = self.0.get_mut(root) else {
            return;
        };
        // Shell namespaces can have children whose filesystem paths aren't
        // descendants of the namespace's parsing name. Use the rendered
        // parent/child relationship as well as paths queued for expansion.
        if let Some(at) = rows
            .data
            .iter()
            .position(|r| r.open && r.root.as_ref() == root && r.path == path)
        {
            let depth = rows.data[at].depth;
            for child in rows.data[at + 1..].iter().take_while(|r| r.depth > depth) {
                if child.open {
                    open.remove(&child.path);
                }
            }
        }
        open.retain(|key| !key.starts_with(path));
        if open.is_empty() {
            self.0.remove(root);
        }
    }
}
