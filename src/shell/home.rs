//! Read the Shell's Home view on its enumeration STA. A Home entry can
//! be a cloud document without a local file. Keep its Shell identity for
//! re-binding and never send that identity to filesystem operations.
use super::{
    folder::{Child, time},
    properties::{self, PROVIDER, key},
};
use crate::locale::{Text, tr};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, OnceLock},
    time::{Duration, Instant, SystemTime},
};
use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        UI::Shell::{
            IShellItem, IShellItem2, SIGDN, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY,
        },
    },
    core::{Interface, w},
};

pub(crate) const HOME: &str = "shell:::{F874310E-B6B7-47DC-BC84-B9E6B38F5903}";
pub(crate) const QUICK_ACCESS: &str = "shell:::{679F85CB-0220-4080-B29B-5540CC05AAB6}";

/// A single Quick access enumeration can populate the navigation tree and
/// Home, even when both start at launch. Only the two workers call read().
/// Keep owned values here, never a PIDL or interface from another apartment.
#[derive(Default)]
pub(crate) struct QuickAccess {
    confirm: bool,
    rows: OnceLock<(Instant, Vec<Pin>)>,
}

pub(crate) struct Pin {
    pub label: String,
    pub path: PathBuf,
    pub pinned: bool,
}

impl QuickAccess {
    pub(crate) fn new(confirm: bool) -> Self {
        Self {
            confirm,
            ..Default::default()
        }
    }

    pub(crate) fn current(&self, age: Duration) -> bool {
        self.rows
            .get()
            .is_none_or(|(at, rows)| !rows.is_empty() && at.elapsed() < age)
    }

    /// Take an already available snapshot on the UI thread. Never wait
    /// for another apartment to finish, or start a Shell read from here.
    pub(crate) fn ready(&self) -> Option<&[Pin]> {
        self.rows.get().map(|(_, rows)| rows.as_slice())
    }

    pub(crate) fn read(&self) -> &[Pin] {
        &self
            .rows
            .get_or_init(|| {
                #[cfg(feature = "comparison")]
                if let Some(places) = std::env::var_os("RSEXPLORER_COMPARE_PLACES") {
                    let rows = std::env::split_paths(&places)
                        .map(|path| Pin {
                            label: path
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into(),
                            path,
                            pinned: true,
                        })
                        .collect();
                    return (Instant::now(), rows);
                }
                let rows = quick_access(self.confirm).unwrap_or_default();
                (Instant::now(), rows)
            })
            .1
    }
}

/// Quick access can return a compound parsing name for a namespace item.
/// Match the Recycle Bin by its class ID in every Windows display language.
pub(crate) fn quick_path(path: PathBuf) -> Option<PathBuf> {
    if !path.as_os_str().as_encoded_bytes().starts_with(b"::") {
        return Some(path);
    }
    let leaf = path.to_str()?.rsplit('\\').next()?;
    (crate::listing::namespace_path(leaf) == Some(crate::listing::RECYCLE_PLACE))
        .then(|| PathBuf::from(crate::listing::RECYCLE_PLACE))
}

fn quick_access(confirm: bool) -> Result<Vec<Pin>, String> {
    use windows::Win32::UI::Shell::{IContextMenu, SHCONTF_FOLDERS};
    let mut rows = Vec::new();
    super::folder::enumerate(
        QUICK_ACCESS.as_ref(),
        tr(Text::QuickAccess),
        SHCONTF_FOLDERS.0,
        |folder, id| {
            let child = Child { folder, pidl: id.0 };
            let (Some(label), Some(path)) = (child.name(), child.path().and_then(quick_path))
            else {
                return true;
            };
            // Only the refresh after a pin command needs to load each menu.
            // Read both properties on the existing child. Rebinding the full
            // path would parse every ancestor and reopen the sync provider.
            let item = child.item();
            let pinned = if confirm {
                unsafe {
                    folder.GetUIObjectOf::<IContextMenu>(
                        Default::default(),
                        &[id.0.cast_const()],
                        None,
                    )
                }
                .is_ok_and(|menu| super::items::has_command(menu, "unpinfromhome"))
            } else {
                item.as_ref().and_then(pinned).unwrap_or(false)
            };
            rows.push(Pin {
                label,
                path,
                pinned,
            });
            true
        },
    )?;
    Ok(rows)
}

fn provider_state(item: &IShellItem2) -> Option<u32> {
    unsafe { item.GetUInt32(&(*PROVIDER)?) }.ok()
}

static PINNED: LazyLock<Option<PROPERTYKEY>> = LazyLock::new(|| key(w!("System.Home.IsPinned")));

pub(crate) fn pinned(item: &IShellItem2) -> Option<bool> {
    unsafe { item.GetBool(&(*PINNED)?) }
        .ok()
        .map(|v| v.as_bool())
}

/// The names of folders as the address bar has them. Many paths begin alike, and the Shell looks
/// at the disk for each name, so every folder on the way is asked for its name once.
#[derive(Default)]
pub(crate) struct Trails(Mutex<HashMap<String, Vec<String>>>);

impl Trails {
    /// The names of the folders down to a path: from the desktop, and without This PC. A folder
    /// that is gone still has its place. Asks the disk, so only a worker may.
    pub(crate) fn down_to(&self, path: &Path) -> Option<Vec<String>> {
        self.folder(path, false).0
    }

    /// The same with what a sync provider says of the folder, if one looks after it.
    pub(crate) fn with_state(&self, path: &Path) -> (Option<Vec<String>>, Option<u32>) {
        self.folder(path, super::content::synced(path))
    }

    fn folder(&self, path: &Path, synced: bool) -> (Option<Vec<String>>, Option<u32>) {
        let Ok(item) = super::shell_item(path) else {
            let gone = || {
                let mut names = self.down_to(path.parent()?)?;
                names.push(path.file_name()?.to_string_lossy().into_owned());
                Some(names)
            };
            return (gone(), None);
        };
        let state = synced.then(|| provider_state(&item.cast().ok()?)).flatten();
        let mut names = self.climb(item);
        // The disk can write a name in other letters than the path does. Explorer keeps the path's.
        for (name, part) in names
            .iter_mut()
            .flat_map(|names| names.iter_mut().rev().zip(path.iter().rev()))
        {
            if let Some(part) = part.to_str()
                && name.to_lowercase() == part.to_lowercase()
            {
                part.clone_into(name);
            }
        }
        (names, state)
    }

    fn climb(&self, mut item: IShellItem) -> Option<Vec<String>> {
        const COMPUTER: &str = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
        let known = || self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut passed = Vec::new();
        let mut names = loop {
            let id = display_name(&item, SIGDN_DESKTOPABSOLUTEPARSING)
                .ok()
                .flatten();
            if let Some(names) = id.as_ref().and_then(|id| known().get(id).cloned()) {
                break names;
            }
            // Nothing is above the desktop, which has no name in a trail.
            let Ok(above) = (unsafe { item.GetParent() }) else {
                break Vec::new();
            };
            let computer = id
                .as_ref()
                .is_some_and(|id| id.eq_ignore_ascii_case(COMPUTER));
            let name = if computer {
                None
            } else {
                Some(display_name(&item, SIGDN_NORMALDISPLAY).ok()??)
            };
            passed.push((id, name));
            item = above;
        };
        for (id, name) in passed.into_iter().rev() {
            names.extend(name);
            if let Some(id) = id {
                known().insert(id, names.clone());
            }
        }
        Some(names)
    }
}

fn display_name(item: &IShellItem, kind: SIGDN) -> windows::core::Result<Option<String>> {
    Ok(properties::text(unsafe { item.GetDisplayName(kind) }?))
}
/// The website of an address, which is where Home says a link is.
pub(crate) fn website(address: &Path) -> Option<&str> {
    let (_, rest) = address.to_str()?.split_once("://")?;
    rest.split(['/', '?', '#'])
        .next()
        .filter(|host| !host.is_empty())
}

fn text(item: &IShellItem2, key: Option<PROPERTYKEY>) -> Option<String> {
    properties::text(unsafe { item.GetString(&key?) }.ok()?)
}

/// SHGDN_FORPARSING can return just a leaf name for remote documents.
/// Rebind through the same parent by the full item identity, never by
/// a duplicate display name. The URL itself is not used for launching.
pub(crate) fn identity(child: &Child<'_>) -> Option<PathBuf> {
    let path = child.path()?;
    if path.is_absolute() || path.as_os_str().as_encoded_bytes().starts_with(b"::") {
        return Some(path);
    }
    static URL: LazyLock<Option<PROPERTYKEY>> = LazyLock::new(|| key(w!("System.ItemUrl")));
    let url = text(&child.item()?, *URL)?;
    url.starts_with("https://").then(|| PathBuf::from(url))
}

#[derive(Default)]
pub(crate) struct File {
    pub accessed: Option<SystemTime>,
    pub modified: Option<SystemTime>,
    pub bytes: Option<u64>,
    pub pinned: bool,
    pub account: Option<String>,
    pub activity: Option<String>,
    pub status: Option<u32>,
    pub location: Option<String>,
}

impl File {
    /// `synced` tells whether there can be a state. A document that is only online has its own.
    pub(crate) fn read(child: &Child<'_>, local: bool, synced: bool) -> Self {
        let Some(item) = child.item() else {
            return Self::default();
        };
        static ACCESSED: LazyLock<Option<PROPERTYKEY>> =
            LazyLock::new(|| key(w!("System.DateAccessed")));
        static MODIFIED: LazyLock<Option<PROPERTYKEY>> =
            LazyLock::new(|| key(w!("System.DateModified")));
        static BYTES: LazyLock<Option<PROPERTYKEY>> = LazyLock::new(|| key(w!("System.Size")));
        static ACCOUNT: LazyLock<Option<PROPERTYKEY>> =
            LazyLock::new(|| key(w!("System.WebAccountID")));
        static ACTIVITY: LazyLock<Option<PROPERTYKEY>> =
            LazyLock::new(|| key(w!("System.ActivityInfo")));
        static FOLDER: LazyLock<Option<PROPERTYKEY>> =
            LazyLock::new(|| key(w!("System.ItemFolderPathDisplay")));
        let date = |key: Option<PROPERTYKEY>| time(unsafe { item.GetFileTime(&key?) }.ok()?);
        Self {
            accessed: date(*ACCESSED),
            modified: date(*MODIFIED),
            // A cloud link has no file size on this computer.
            bytes: BYTES
                .as_ref()
                .filter(|_| local)
                .and_then(|k| unsafe { item.GetUInt64(k) }.ok()),
            pinned: pinned(&item).unwrap_or(false),
            account: text(&item, *ACCOUNT),
            activity: text(&item, *ACTIVITY),
            status: synced.then(|| provider_state(&item)).flatten(),
            location: if local { None } else { text(&item, *FOLDER) },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trail_starts_at_the_desktop_and_keeps_the_letters_of_the_path() {
        let _apartment = crate::shell::Apartment::ole().unwrap();
        // The user's own folder is on the desktop, whatever it is called there.
        let own = PathBuf::from(std::env::var_os("USERPROFILE").unwrap());
        let trail = |path: &Path| Trails::default().down_to(path);
        assert_eq!(trail(&own).unwrap().len(), 1);
        let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let names = trail(&windows.join("SYSTEM32")).unwrap();
        assert_eq!(names.len(), windows.join("system32").iter().count() - 1);
        assert_eq!(names.last().unwrap(), "SYSTEM32");
        let gone = trail(&windows.join(r"No such folder\at all")).unwrap();
        assert_eq!(gone[..gone.len() - 2], names[..names.len() - 1]);
        assert_eq!(gone[gone.len() - 2..], ["No such folder", "at all"]);
        // What was asked for before changes nothing, in whatever order and letters.
        let shared = Trails::default();
        for path in [
            windows.join("SYSTEM32"),
            windows.clone(),
            windows.join(r"system32\drivers"),
            windows.join(r"No such folder\at all"),
            windows.join("system32"),
            own.join("Downloads"),
            own.clone(),
        ] {
            assert_eq!(shared.down_to(&path), trail(&path), "{}", path.display());
        }
    }

    /// Compares with the slow way for everything Home shows. Reads only, and says no names.
    #[test]
    #[ignore = "Read-only look at Home in a profile with synced and other folders"]
    fn only_what_a_provider_looks_after_has_a_state() {
        use crate::shell::{content::synced, folder::walk};
        let _apartment = crate::shell::Apartment::ole().unwrap();
        let (mut inside, mut outside, mut states) = (0, 0, 0);
        for view in [QUICK_ACCESS, HOME] {
            walk(view, "Home", |child| {
                if let (Some(path), Some(item)) = (child.path(), child.item())
                    && path.is_absolute()
                {
                    let state = provider_state(&item).unwrap_or(0);
                    let known = synced(&path) || path.parent().is_some_and(synced);
                    assert!(
                        known || state == 0,
                        "a state of {state} outside a synced folder"
                    );
                    states += usize::from(state != 0);
                    if known { inside += 1 } else { outside += 1 }
                }
                true
            })
            .unwrap();
        }
        println!("{inside} in synced folders, {outside} in others, {states} with a state");
        assert!(inside > 0 && outside > 0 && states > 0);
    }

    #[test]
    fn a_link_is_on_its_website() {
        for (address, host) in [
            (
                "https://www.example.org/papers/a.pdf",
                Some("www.example.org"),
            ),
            ("https://example.org?id=2", Some("example.org")),
            ("https://", None),
            (r"C:\Papers\a.pdf", None),
        ] {
            assert_eq!(website(Path::new(address)), host);
        }
    }

    #[test]
    fn quick_access_normalizes_shell_identities_without_using_visible_labels() {
        let path = PathBuf::from(r"C:\Desktop\Recycle Bin");
        assert_eq!(quick_path(path.clone()), Some(path));
        for id in [
            "::{645FF040-5081-101B-9F08-00AA002F954E}",
            r"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\::{645ff040-5081-101b-9f08-00aa002f954e}",
        ] {
            assert_eq!(
                quick_path(id.into()),
                Some(crate::listing::RECYCLE_PLACE.into())
            );
        }
        assert!(quick_path("::{00000000-0000-0000-0000-000000000000}".into()).is_none());
    }

    #[test]
    fn only_inflight_and_recent_shell_results_can_be_shared() {
        let age = Duration::from_secs(5);
        let quick = QuickAccess::default();
        assert!(quick.current(age));
        assert!(quick.ready().is_none());
        let pin = || Pin {
            label: "Downloads".into(),
            path: r"C:\Downloads".into(),
            pinned: true,
        };
        assert!(quick.rows.set((Instant::now(), vec![pin()])).is_ok());
        assert!(quick.current(age));
        assert!(!quick.current(Duration::ZERO));
        assert!(std::ptr::eq(quick.ready().unwrap(), quick.read()));
        let empty = QuickAccess::new(true);
        assert!(empty.rows.set((Instant::now(), Vec::new())).is_ok());
        assert!(!empty.current(age));
    }

    #[test]
    #[ignore = "Read-only comparison of Quick access sync badges on a Windows profile with local pins"]
    fn quick_access_sync_badges_match_the_destination() {
        let _apartment = crate::shell::Apartment::ole().unwrap();
        let rows = quick_access(false).unwrap();
        let mut checked = 0;
        for row in rows {
            if row.path.is_absolute() && crate::shell::content::fixed_drive(&row.path) {
                assert_eq!(
                    Trails::default().with_state(&row.path).1,
                    crate::listing::provider_state(&row.path),
                    "Wrong status at Quick access row {checked}"
                );
                checked += 1;
            }
        }
        assert!(checked > 0);
    }
}
