//! Paths of names below the folder that is searched.

use super::{IdMap, MAX_DEPTH, Named, ROOT, Tree};

/// Builds the paths of one search's matches. The folder paths it makes are kept for the matches after, up to a
/// limit, and every path is built in the same buffer.
pub(crate) struct Paths<'t> {
    tree: &'t Tree,
    scope: u32,
    /// Path of each folder seen, from the searched one down, each with a separator at its end.
    dirs: IdMap<Box<[u8]>>,
    /// Bytes that `dirs` holds.
    kept: usize,
    path: Vec<u8>,
}

/// How many bytes of folder paths are kept. Folders can be nested so deep that a few thousand of them would take
/// more than the index itself.
const KEPT: usize = 4 << 20;

impl<'t> Paths<'t> {
    /// The paths below folder `scope`.
    pub(crate) fn new(tree: &'t Tree, scope: u32) -> Paths<'t> {
        Paths {
            tree,
            scope,
            dirs: IdMap::default(),
            kept: 0,
            path: Vec::with_capacity(256),
        }
    }

    /// Path of a name from the searched folder down, in WTF-8, such as `me\notes.txt`; `None` for one that isn't below it.
    pub(crate) fn of(&mut self, named: Named) -> Option<&[u8]> {
        self.folder(named.parent)?;
        self.path.extend_from_slice(self.tree.names.get(named.name).bytes);
        Some(&self.path)
    }

    /// Puts the path of folder `dir` into `path`.
    fn folder(&mut self, dir: u32) -> Option<()> {
        self.path.clear();
        let mut chain = Vec::new();
        let mut at = dir;
        while at != self.scope {
            if let Some(known) = self.dirs.get(&at) {
                self.path.extend_from_slice(known);
                break;
            }
            let rec = self.tree.rec(at).filter(|rec| rec.named())?;
            if at == ROOT || chain.len() >= MAX_DEPTH {
                return None;
            }
            chain.push(rec.name);
            at = rec.parent;
        }
        if chain.is_empty() {
            return Some(());
        }
        for &name in chain.iter().rev() {
            self.path.extend_from_slice(self.tree.names.get(name).bytes);
            self.path.push(b'\\');
        }
        // Only the folder itself is kept, not each above it: its siblings' matches come next to it anyway.
        if self.kept + self.path.len() > KEPT {
            self.dirs.clear();
            self.kept = 0;
        }
        self.kept += self.path.len();
        self.dirs.insert(dir, self.path.as_slice().into());
        Some(())
    }
}
