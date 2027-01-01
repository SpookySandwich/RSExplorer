//! The folders that hold what a search may find.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};

/// The folders to look into for the files and folders that a [`Source`](super::Source) named: those they are in, and
/// the ones on the way there. The program goes through these as it goes through any folder. So it sees only what its
/// user may see, as it is now, and applies its own rules, and the index saves it all other folders.
#[derive(Debug, Clone)]
pub struct Folders {
    /// Each folder's folders by their names. The first one is the searched folder itself. They refer to each other by
    /// their places here, because folders can be nested too deep for one to hold the next.
    all: Vec<HashMap<OsString, usize>>,
    /// The folder of the last path, and its place: what is found often lies side by side.
    last: (PathBuf, usize),
}

impl Default for Folders {
    fn default() -> Folders {
        Folders {
            all: vec![HashMap::new()],
            last: (PathBuf::new(), Folders::SEARCHED),
        }
    }
}

impl Folders {
    /// The searched folder itself.
    pub const SEARCHED: usize = 0;

    /// Takes in the folders on the way to `path`, which goes down from the searched folder. False, with nothing taken
    /// in, for a path that leads anywhere else.
    pub fn insert(&mut self, path: &Path) -> bool {
        let Some(parent) = path.parent() else {
            return false;
        };
        if parent == self.last.0 && path.file_name().is_some() {
            return true;
        }
        // A colon names a stream of a file, or a drive.
        let plain =
            |part: Component<'_>| matches!(part, Component::Normal(name) if !name.as_encoded_bytes().contains(&b':'));
        if !path.components().all(plain) {
            return false;
        }
        let mut at = Folders::SEARCHED;
        for name in parent.iter() {
            let next = self.all.len();
            let place = self
                .all
                .get_mut(at)
                .map(|folder| *folder.entry(name.to_owned()).or_insert(next));
            at = place.unwrap_or(Folders::SEARCHED);
            if at == next {
                self.all.push(HashMap::new());
            }
        }
        self.last = (parent.to_owned(), at);
        true
    }

    /// The folder called `name` right inside `folder`, if anything below it may match. The rest can be passed over.
    #[must_use]
    pub fn inside(&self, folder: usize, name: &OsStr) -> Option<usize> {
        self.all.get(folder)?.get(name).copied()
    }
}
