//! A Shell namespace must be bound, enumerated and released on the same STA. Nothing
//! borrowed from a child PIDL escapes the callback. Workers return ordinary Rust values.

use crate::shell::folder::enumerate;
pub(crate) use crate::shell::folder::{Child, walk};
use crate::shell::windows_error;
use futures_channel::oneshot;
use gpui::{Pixels, Point};
use std::{collections::HashSet, path::PathBuf, thread};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PROCESS_ABORTED};
use windows::Win32::{
    Foundation::HWND,
    UI::Shell::{IContextMenu, SHCONTF_FOLDERS, SHCONTF_NONFOLDERS},
};

pub(crate) fn shell_worker<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> oneshot::Receiver<Result<T, String>> {
    let (sender, receiver) = oneshot::channel();
    let _ = thread::Builder::new()
        .name("RSExplorer namespace STA".into())
        .spawn(move || {
            if !sender.is_canceled() {
                let _ = sender.send(work());
            }
        });
    receiver
}

pub(crate) async fn receive<T>(result: oneshot::Receiver<Result<T, String>>) -> Result<T, String> {
    result.await.map_err(|_| {
        windows_error(
            ERROR_PROCESS_ABORTED,
            "The Windows Shell worker stopped unexpectedly",
        )
    })?
}

/// A Quick access pin or a device can offer verbs which its file system
/// destination does not. Resolve every member in the original namespace and
/// only ask for its menu if the complete selection is still there.
pub(crate) struct Objects {
    pub root: &'static str,
    pub title: &'static str,
    pub folders_only: bool,
    pub paths: Vec<PathBuf>,
}

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Menu(Point<Pixels>, f32, bool),
    Properties,
    Open,
}

impl Objects {
    pub(crate) fn context(self, owner: HWND) -> Result<IContextMenu, String> {
        // Compare the complete parsing identities. Path equality can silently
        // coalesce distinct cloud identifiers containing consecutive slashes.
        let mut wanted: HashSet<_> = self
            .paths
            .into_iter()
            .map(PathBuf::into_os_string)
            .collect();
        let mut folder = None;
        let mut selected = Vec::with_capacity(wanted.len());
        let flags = SHCONTF_FOLDERS.0
            | if self.folders_only {
                0
            } else {
                SHCONTF_NONFOLDERS.0
            };
        enumerate(self.root.as_ref(), self.title, flags, |parent, id| {
            let child = Child {
                folder: parent,
                pidl: id.0,
            };
            let identity = match self.root {
                crate::shell::home::HOME => crate::shell::home::identity(&child),
                crate::shell::home::QUICK_ACCESS => {
                    child.path().and_then(crate::shell::home::quick_path)
                }
                _ => child.path(),
            };
            let Some(path) = identity else {
                return true;
            };
            if wanted.remove(path.as_os_str()) {
                folder.get_or_insert_with(|| parent.clone());
                selected.push(id);
            }
            !wanted.is_empty()
        })?;
        let Some(folder) = folder.filter(|_| wanted.is_empty()) else {
            return Err(windows_error(
                ERROR_FILE_NOT_FOUND,
                "An item is no longer available in. Refresh the list",
            ));
        };
        let ids = selected
            .iter()
            .map(|id| id.0.cast_const())
            .collect::<Vec<_>>();
        unsafe { folder.GetUIObjectOf::<IContextMenu>(owner, &ids, None) }
            .map_err(|error| crate::shell::failed("Could not get actions for these items", error))
    }

    pub fn perform(self, owner: isize, action: Action) -> Result<(), String> {
        let _apartment = crate::shell::Apartment::ole()?;
        let hwnd = HWND(owner as *mut _);
        let context = self.context(hwnd)?;
        if !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)) }.as_bool() {
            return Err(String::new());
        }
        if let Action::Menu(at, scale, extended) = action {
            crate::classic_menu::show_context(owner, at, scale, context, extended)
        } else {
            let verb = if matches!(action, Action::Open) {
                "open"
            } else {
                "properties"
            };
            crate::shell::capture::allow_operation(verb)?;
            crate::shell::items::invoke_context(context, verb, Some(hwnd))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Read-only inspection of Home in a profile with both local and online recent documents"]
    fn home_open_actions() {
        let _apartment = crate::shell::Apartment::ole().unwrap();
        let mut local = None;
        let mut online = None;
        walk(crate::shell::home::HOME, "Home", |child| {
            if matches!(child.folder_and_shared(), Some((false, _)))
                && let Some(path) = crate::shell::home::identity(child)
            {
                if path.is_absolute() {
                    local.get_or_insert(path);
                } else if path.as_os_str().as_encoded_bytes().starts_with(b"https://") {
                    online.get_or_insert(path);
                }
            }
            local.is_none() || online.is_none()
        })
        .unwrap();
        for (label, path) in [("local", local), ("online", online)] {
            let objects = crate::home::files(vec![
                path.unwrap_or_else(|| panic!("Missing {label} document")),
            ]);
            let menu = objects.context(HWND::default()).unwrap();
            assert!(
                crate::shell::items::has_command(menu, "open"),
                "Missing {label} open action"
            );
        }
    }

    #[test]
    #[ignore = "Requires a Windows profile with Recycle Bin pinned to Quick access"]
    fn read_pinned_recycle_bin_actions() {
        let _apartment = crate::shell::Apartment::ole().unwrap();
        let objects = Objects {
            root: crate::shell::home::QUICK_ACCESS,
            title: "Quick access",
            folders_only: true,
            paths: vec![PathBuf::from(crate::listing::RECYCLE_PLACE)],
        };
        let menu = objects.context(HWND::default()).unwrap();
        assert!(crate::shell::items::has_command(
            menu.clone(),
            "unpinfromhome"
        ));
        assert!(crate::shell::items::has_command(menu, "properties"));
    }
}
