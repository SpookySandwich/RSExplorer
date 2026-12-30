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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::places_tree::THIS_PC_PLACE;
    #[test]
    fn a_cloud_folder_and_its_copy_under_a_drive_expand_independently() {
        let pc = Path::new(THIS_PC_PLACE);
        let cloud = Path::new(r"D:\Cloud");
        let folder = Path::new(r"D:\Cloud\Work");
        let mut tree = Branches::default();
        for (root, path) in [
            (pc, pc),
            (pc, Path::new(r"D:\")),
            (pc, cloud),
            (cloud, cloud),
            (cloud, folder),
        ] {
            assert!(tree.expand(root, path));
        }
        assert!(!tree.has(pc, folder));
        assert!(tree.anywhere(folder));
        tree.collapse(pc, pc, &Rows::default());
        assert!(!tree.has(pc, cloud));
        assert!(tree.has(cloud, cloud) && tree.has(cloud, folder));
        tree.collapse(cloud, cloud, &Rows::default());
        assert!(!tree.anywhere(folder));
    }

    #[test]
    fn releasing_one_subtree_keeps_the_other_users_of_its_listing() {
        let pc = Path::new(THIS_PC_PLACE);
        let root = Path::new(r"D:\Projects");
        let sub = Path::new(r"D:\Projects\One");
        let other = Path::new(r"D:\Projects\OneMore");
        let mut tree = Branches::default();
        for path in [root, sub, other] {
            tree.expand(pc, path);
        }
        tree.expand(root, sub);
        tree.collapse(pc, sub, &Rows::default());
        assert!(tree.has(pc, other));
        assert!(!tree.has(pc, sub));
        assert!(tree.anywhere(sub));
        tree.empty(sub);
        assert!(!tree.anywhere(sub));
    }
}
