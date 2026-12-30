//! One activation path for folders, search results and Shell pages. Resolve
//! shortcuts on a worker and carry the requested destination across that job.
use super::{Command, RSExplorer, on_worker, work};
use crate::listing::sources;
use crate::{
    shell::{self, Request, shortcut},
    tabs::OpenInTab,
};
use gpui::{Context, Window};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Destination {
    Current,
    Tab,
    Window,
}

/// The keyboard and a completed double-click use the same command map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Activation {
    Open,
    Tab,
    Window,
    Properties,
}

impl Activation {
    pub(crate) fn from_keys(control: bool, shift: bool, alt: bool) -> Option<Self> {
        match (control, shift, alt) {
            (false, false, false) => Some(Self::Open),
            (true, false, false) => Some(Self::Tab),
            (false, true, false) => Some(Self::Window),
            (false, false, true) => Some(Self::Properties),
            _ => None,
        }
    }

    pub(crate) fn clicked(release: &crate::click::Release, selected: bool) -> Option<Command> {
        let m = release.modifiers;
        // Ctrl can deselect the row on the first click. Never let the
        // second one activate unrelated rows that remain selected.
        if !release.activate || !selected || m.platform || m.function {
            return None;
        }
        Self::from_keys(m.control, m.shift, m.alt).map(Self::command)
    }

    pub(crate) fn command(self) -> Command {
        match self {
            Self::Open => Command::OpenSelection,
            Self::Tab => Command::OpenInTab,
            Self::Window => Command::NewWindowSelection,
            Self::Properties => Command::Properties,
        }
    }
}

pub(super) enum AddressTarget {
    Folder(PathBuf),
    Document(PathBuf),
    /// Neither. Windows may know a program, a page or a place of that name.
    Unknown,
}

/// Only after ordinary folder enumeration has failed. Keep metadata and
/// Shell link resolution on the listing worker. A path is one whole item,
/// never a command line or a URL. Container failures stay browse errors.
pub(super) fn typed_file(path: &Path) -> Option<AddressTarget> {
    if sources::is_container(path)
        || !path.is_absolute()
        || shell::shell_path(path).is_err()
        || !path.is_file()
    {
        return None;
    }
    if shortcut::is_link(path) {
        let _apt = shell::Apartment::ole().ok()?;
        if let Some(target) = shortcut::folder_target(path) {
            return Some(AddressTarget::Folder(target));
        }
    }
    Some(AddressTarget::Document(path.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_literal_existing_documents_can_use_the_address_fallback() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let file = dir.join("Cargo.toml");
        assert!(matches!(typed_file(&file),Some(AddressTarget::Document(path)) if path==file));
        for other in [
            dir.into(),
            dir.join("Cargo.toml /test"),
            PathBuf::from("Cargo.toml"),
            dir.join("tests/fixtures/compressed-folder.zip"),
            dir.join("unknown.abc:null"),
        ] {
            assert!(typed_file(&other).is_none());
        }
    }
}

#[derive(Default)]
pub(crate) struct Targets {
    pub(crate) files: Vec<PathBuf>,
    /// Files inside compressed folders. Windows takes them out to open them.
    pub(crate) members: Vec<shell::archive::Item>,
    pub(crate) folders: Vec<PathBuf>,
    /// Everything that is selected, when a file has the focus. Its command gets all of it.
    pub(crate) together: Vec<PathBuf>,
}

/// Whether an item opens as a folder here, itself or where a shortcut leads.
fn browsed(path: &Path) -> bool {
    sources::is_container(path) && sources::opens_here(path)
        || shortcut::folder_target(path).is_some()
}

impl Targets {
    fn count(&self) -> usize {
        self.files.len() + self.members.len() + self.folders.len()
    }

    fn paths(&self) -> Vec<PathBuf> {
        let members = self.members.iter().map(|member| &member.path);
        let named = self.files.iter().chain(members).chain(&self.folders);
        named.cloned().collect()
    }

    fn needs_resolution(&self) -> bool {
        let special = |p: &PathBuf| shortcut::is_link(p) || sources::is_container(p);
        match self.together.first() {
            Some(first) => special(first),
            None => self.files.iter().any(special),
        }
    }

    fn resolve(mut self, destination: Destination) -> Result<Self, String> {
        if self.needs_resolution() {
            let _apt = shell::Apartment::ole()?;
            if self.together.first().is_some_and(|first| !browsed(first)) {
                return Ok(self);
            }
            self.together.clear();
            self.files.retain(|path| {
                if sources::is_container(path)
                    && (destination != Destination::Current || sources::opens_here(path))
                {
                    self.folders.push(path.clone());
                    return false;
                }
                if let Some(folder) = shortcut::folder_target(path) {
                    self.folders.push(folder);
                    return false;
                }
                true
            });
        }
        Ok(self)
    }
}

impl RSExplorer {
    pub(super) fn open_selection(
        &mut self,
        one: Option<usize>,
        destination: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut targets = Targets::default();
        let mut push = |i: usize| {
            if let Some(item) = self.entries.get(i) {
                if item.is_dir {
                    targets.folders.push(item.path.clone());
                } else if let Some(archive) = item.archive() {
                    targets.members.push(shell::archive::Item {
                        archive: Some(archive.to_owned()),
                        path: item.path.clone(),
                    });
                } else {
                    targets.files.push(item.path.clone());
                }
            }
        };
        // Only explicitly addressed rows (e.g. middle-click) bypass selection.
        // A dotted focus rectangle alone is never an instruction to open.
        if let Some(index) = one {
            push(index);
        } else {
            for &i in self.selected.iter() {
                push(i);
            }
        }
        if one.is_none()
            && destination == Destination::Current
            && targets.members.is_empty()
            && self.selected.len() > 1
        {
            let paths = self.paths_from_cursor();
            if paths
                .first()
                .is_some_and(|first| targets.files.contains(first))
            {
                targets.together = paths;
            }
        }
        self.open_targets(targets, destination, window, cx);
    }

    pub(crate) fn open_targets(
        &mut self,
        mut targets: Targets,
        destination: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if targets.count() == 0 {
            return;
        }
        // A page has no folders of its own among its files.
        if destination == Destination::Current
            && targets.together.is_empty()
            && targets.files.len() == targets.count()
            && targets.files.len() > 1
        {
            targets.together = targets.files.clone();
        }
        if !targets.needs_resolution() {
            self.open_resolved(targets, destination, window, cx);
            return;
        }
        let sources = targets.paths();
        if self.operations.touch(&sources) {
            return;
        }
        let task = self.operations.start(work::Task::on(sources));
        let generation = self.generation;
        cx.spawn_in(window, async move |this, cx| {
            let result = on_worker("rsexplorer-resolve", move || targets.resolve(destination))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
            let _ = this.update_in(cx, |app, window, cx| {
                app.operations.finish(task);
                if generation == app.generation {
                    match result {
                        Ok(targets) => app.open_resolved(targets, destination, window, cx),
                        Err(e) => app.error = Some(e),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The Desktop includes a browsable link to Control Panel, and This PC can
    /// have a phone. Let Windows own those from every entry point.
    pub(super) fn open_system_place(&mut self, path: &Path) -> bool {
        let Some(result) = crate::launch::outside(path) else {
            return false;
        };
        self.error = result.err().map(|e| e.to_string());
        true
    }

    fn open_resolved(
        &mut self,
        mut targets: Targets,
        destination: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !targets.together.is_empty() {
            self.run_shell(Request::Open(targets.together), window, cx);
            return;
        }
        if targets.count() > shell::confirm::FOLDER_LIMIT {
            return;
        }
        targets.folders.retain(|path| !self.open_system_place(path));
        if destination == Destination::Tab {
            if !targets.folders.is_empty() {
                self.dispatch(Command::FocusList, window, cx);
            }
            for path in targets.folders {
                window.dispatch_action(Box::new(OpenInTab(path)), cx);
            }
            return;
        }
        if destination == Destination::Current
            && targets.count() == 1
            && let Some(path) = targets.folders.pop()
        {
            self.open_place(path, window, cx);
            return;
        }
        if !targets.members.is_empty() {
            // One operation runs at a time, so files selected along with them go in the same one.
            let files = targets.files.into_iter().map(|path| shell::archive::Item {
                archive: None,
                path,
            });
            let items = files.chain(targets.members).collect();
            self.archive_action(items, shell::archive::Action::Open, window, cx);
        } else if !targets.files.is_empty() {
            self.run_shell(Request::Open(targets.files), window, cx);
        }
        for path in targets.folders {
            if let Err(e) = crate::windows_ui::new_window(Some(path), cx) {
                self.error = Some(e.to_string());
                break;
            }
        }
    }
}
