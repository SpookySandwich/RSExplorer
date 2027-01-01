//! Where a trail begins. Windows has the same folder in more than one place: below its drive, and
//! below the user's own folder or a synced one, which are places on the desktop. Explorer shows
//! the one a folder was reached by, in its trail, its name, its address and the navigation pane.
use super::{
    Location, Section, known_folder, names,
    paths::{same_path, within},
};
use std::path::{Path, PathBuf};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Videos,
};

/// A place on the desktop that a trail begins at. A trail without one begins at This PC.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Root {
    pub path: PathBuf,
    pub name: String,
}

impl Root {
    pub(crate) fn is(&self, path: &Path) -> bool {
        same_path(&self.path, path)
    }

    /// The place a folder is in when nothing says how it was reached.
    pub(crate) fn of(path: &Path, locations: &[Location]) -> Option<Self> {
        synced(path, locations).or_else(|| {
            let (own, name) = names::profile()?;
            (path.is_absolute() && within(path, own)).then(|| Self {
                path: own.clone(),
                name: name.clone(),
            })
        })
    }

    /// The place a row of Quick access opens. The user's folders are places of their own there,
    /// unless they are synced.
    pub(crate) fn pinned(path: &Path, name: &str, locations: &[Location]) -> Option<Self> {
        synced(path, locations)
            .or_else(|| {
                users(path).then(|| Self {
                    path: path.to_owned(),
                    name: name.to_owned(),
                })
            })
            .or_else(|| Self::of(path, locations))
    }

    /// The place of one of the user's folders that was typed by its name alone.
    pub(crate) fn called(path: &Path, locations: &[Location]) -> Option<Self> {
        users(path)
            .then(|| Self::pinned(path, &super::shell_name(path)?, locations))
            .flatten()
    }

    /// The place of a folder opened from another, or typed while the other was in view. What is
    /// inside the folder in view stays in its trail, and so do the folders it is in.
    pub(crate) fn next(
        path: &Path,
        here: &Path,
        root: Option<&Self>,
        typed: bool,
        locations: &[Location],
    ) -> Option<Self> {
        let inside = here == Path::new(crate::places_tree::THIS_PC_PLACE)
            || here.is_absolute() && within(path, here);
        if inside || !typed && here.is_absolute() && within(here, path) {
            return root.filter(|root| within(path, &root.path)).cloned();
        }
        Self::of(path, locations)
    }
}

/// Whether a folder is one of those Windows makes for everyone who uses it.
fn users(path: &Path) -> bool {
    [
        FOLDERID_Desktop,
        FOLDERID_Documents,
        FOLDERID_Downloads,
        FOLDERID_Music,
        FOLDERID_Pictures,
        FOLDERID_Videos,
    ]
    .iter()
    .filter_map(known_folder)
    .any(|own| same_path(&own, path))
}

fn synced(path: &Path, locations: &[Location]) -> Option<Root> {
    locations
        .iter()
        .filter(|place| place.section == Section::Tree && place.path.is_absolute())
        .filter(|place| within(path, &place.path))
        .max_by_key(|place| place.path.components().count())
        .map(|place| Root {
            path: place.path.clone(),
            name: place.label.clone(),
        })
}
