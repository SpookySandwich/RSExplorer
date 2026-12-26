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

#[cfg(test)]
mod tests {
    use super::*;

    fn cloud() -> Vec<Location> {
        vec![Location {
            label: "Cloud".into(),
            path: r"D:\Cloud".into(),
            section: Section::Tree,
        }]
    }

    fn named(root: Option<Root>) -> Option<String> {
        root.map(|root| root.name)
    }

    #[test]
    fn a_typed_folder_keeps_the_trail_it_is_inside_of() {
        let cloud = cloud();
        let next = |path: &str, here: &str, root: Option<&Root>| {
            named(Root::next(
                Path::new(path),
                Path::new(here),
                root,
                true,
                &cloud,
            ))
        };
        // From This PC, and from a folder reached through its drive, everything in it is there.
        let computer = crate::places_tree::THIS_PC_PLACE;
        assert_eq!(next(r"D:\Cloud\a", computer, None), None);
        assert_eq!(next(r"D:\Cloud\a", r"D:\", None), None);
        // From anywhere else it is in the synced folder.
        assert_eq!(next(r"D:\Cloud\a", r"D:\Other", None), Some("Cloud".into()));
        assert_eq!(next(r"D:\Cloud", "::home", None), Some("Cloud".into()));
        let root = Root::of(Path::new(r"d:\cloud\a"), &cloud);
        assert_eq!(
            next(r"D:\Cloud\a\b", r"D:\Cloud\a", root.as_ref()),
            Some("Cloud".into())
        );
        assert_eq!(next(r"D:\Other", r"D:\Cloud\a", root.as_ref()), None);
    }

    #[test]
    fn opening_a_folder_or_what_it_is_in_does_not_change_places() {
        let cloud = cloud();
        let open = |path: &str, here: &str, root: Option<&Root>| {
            named(Root::next(
                Path::new(path),
                Path::new(here),
                root,
                false,
                &cloud,
            ))
        };
        assert_eq!(open(r"D:\Cloud", r"D:\Cloud\a", None), None);
        let root = Root::of(Path::new(r"D:\Cloud\a"), &cloud);
        assert_eq!(
            open(r"D:\Cloud", r"D:\Cloud\a", root.as_ref()),
            Some("Cloud".into())
        );
        assert_eq!(open(r"D:\", r"D:\Cloud", root.as_ref()), None);
        assert_eq!(open(r"D:\Cloud\a", r"D:\Links", None), Some("Cloud".into()));
    }

    #[test]
    fn a_pinned_folder_of_the_user_is_a_place_unless_it_is_synced() {
        let downloads = known_folder(&FOLDERID_Downloads).unwrap();
        let pin = Root::pinned(&downloads, "Downloads", &[]).unwrap();
        assert_eq!(
            (pin.path, pin.name.as_str()),
            (downloads.clone(), "Downloads")
        );
        let drive = [Location {
            label: "Synced".into(),
            path: downloads.parent().unwrap().to_owned(),
            section: Section::Tree,
        }];
        let pin = Root::pinned(&downloads, "Downloads", &drive);
        assert_eq!(named(pin), Some("Synced".into()));
    }
}
