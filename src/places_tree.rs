//! Each tab owns the expansion state of its navigation pane. The shared
//! catalog supplies roots. An immutable row snapshot only changes when a
//! branch or the catalog changes, never for hover, scrolling or selection.
use crate::locale::{Text, tr};
use crate::{
    listing::{self, Location, Section, Subfolder, roots::Root},
    network,
    page::shell,
    prefs::TreeOptions,
    tree_view,
};
use gpui::{Context, SharedString};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) const THIS_PC_PLACE: &str = "::thispc";

mod branches;
use branches::Branches;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    Lead,
    Pin,
    Root,
    ThisPc,
    Drive,
    /// A phone or a camera. Windows opens it.
    Device,
    Namespace,
    Branch,
}

#[derive(Clone)]
pub(crate) struct Row {
    pub(crate) root: Arc<Path>,
    pub(crate) path: PathBuf,
    pub(crate) label: SharedString,
    pub(crate) kind: Kind,
    pub(crate) section: Section,
    pub(crate) depth: usize,
    pub(crate) caret: bool,
    pub(crate) open: bool,
    pub(crate) hidden: bool,
}

impl Row {
    pub(crate) fn pinned(&self) -> bool {
        matches!(self.section, Section::QuickAccess { pinned: true })
    }
    /// Where the trail begins of the folder this row opens.
    pub(crate) fn trail_root(&self, locations: &[Location]) -> Option<Root> {
        match self.kind {
            Kind::Pin => Root::pinned(&self.path, &self.label, locations),
            Kind::Root | Kind::Branch if *self.root != *Path::new(THIS_PC_PLACE) => {
                Root::of(&self.path, locations)
            }
            _ => None,
        }
    }
    pub(crate) fn same_position(&self, other: &Self) -> bool {
        self.root == other.root
            && self.kind == other.kind
            && self.section == other.section
            && self.depth == other.depth
            && self.path == other.path
    }
}

#[derive(Default)]
pub(crate) struct Rows {
    pub(crate) data: Vec<Row>,
    pub(crate) layout: tree_view::Layout,
    pub(crate) reveal: Option<usize>,
    pub(crate) expansion: Option<(usize, usize)>,
}

impl Rows {
    fn new(data: Vec<Row>) -> Self {
        let layout = tree_view::Layout::new(data.iter().map(|row| match row.section {
            Section::Lead => 0,
            Section::QuickAccess { .. } => 1,
            Section::Tree | Section::Drive => 2,
        }));
        Self {
            data,
            layout,
            reveal: None,
            expansion: None,
        }
    }

    /// The row for a folder: the one the user picked, or else the closest to it in the tree its
    /// trail runs through. A row of Quick access is never found this way. Without a row for it the
    /// mark stays where it is.
    pub(crate) fn selected(
        &self,
        cwd: &Path,
        root: Option<&Path>,
        picked: Option<usize>,
    ) -> Option<usize> {
        use listing::sources::{in_libraries, libraries_root};
        if let Some(index) = self.reveal {
            return Some(index);
        }
        let libraries = libraries_root().filter(|library| *library == cwd || in_libraries(cwd));
        let tree = root
            .or(libraries)
            .unwrap_or_else(|| Path::new(THIS_PC_PLACE));
        picked
            .filter(|&index| self.data.get(index).is_some_and(|row| row.path == cwd))
            .or_else(|| {
                self.data
                    .iter()
                    .enumerate()
                    .filter(|(_, row)| match row.kind {
                        Kind::Pin => false,
                        Kind::Root | Kind::Drive | Kind::Branch if cwd.is_absolute() => {
                            *row.root == *tree && listing::paths::within(cwd, &row.path)
                        }
                        _ => row.path == cwd,
                    })
                    .max_by_key(|(_, row)| row.path.components().count())
                    .map(|(index, _)| index)
            })
            .or_else(|| {
                let distro = listing::paths::wsl_distribution(cwd)?;
                self.data
                    .iter()
                    .position(|row| {
                        listing::paths::wsl_root(&row.path)
                            .is_some_and(|name| name.eq_ignore_ascii_case(distro))
                    })
                    .or_else(|| {
                        self.data
                            .iter()
                            .position(|row| row.path == Path::new(listing::LINUX_PLACE))
                    })
            })
    }
}

impl Rows {
    /// The row a closed branch leaves for one that was inside it.
    pub(crate) fn nearest(&self, gone: &Row) -> Option<usize> {
        self.data
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                row.root == gone.root
                    && (gone.path.starts_with(&row.path) || *row.path == *row.root)
            })
            .max_by_key(|(_, row)| row.path.components().count())
            .map(|(index, _)| index)
    }
}

/// Libraries and the desktop are in no branch of the pane unless they have a row themselves.
/// Explorer does not go by where Windows keeps the files that describe them.
fn unbranched(cwd: &Path) -> bool {
    use listing::sources::{in_libraries, libraries_root};
    cwd == Path::new(listing::DESKTOP_PLACE) || libraries_root() == Some(cwd) || in_libraries(cwd)
}

/// A typed address may use different casing or a verbatim drive prefix.
/// Respect exact names on case-sensitive volumes. An ambiguous fallback
/// must never expand an arbitrary sibling.
fn match_component<'a>(
    wanted: &Path,
    candidates: impl IntoIterator<Item = &'a Path>,
) -> Option<&'a Path> {
    let mut fallback = None;
    let mut ambiguous = false;
    for child in candidates {
        if listing::paths::same_path(child, wanted) {
            return Some(child);
        }
        if listing::paths::looks_same(child, wanted) {
            if child.file_name() == wanted.file_name() {
                return Some(child);
            }
            if fallback.is_some_and(|p| p != child) {
                ambiguous = true;
            }
            fallback = Some(child);
        }
    }
    fallback.filter(|_| !ambiguous)
}

#[derive(Default)]
struct ExtraRoots {
    desktop: Option<PathBuf>,
    profile: Option<PathBuf>,
    libraries: Option<PathBuf>,
}

impl ExtraRoots {
    fn read() -> Self {
        use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Libraries, FOLDERID_Profile};
        Self {
            desktop: listing::known_folder(&FOLDERID_Desktop),
            profile: listing::known_folder(&FOLDERID_Profile),
            libraries: listing::known_folder(&FOLDERID_Libraries),
        }
    }
}

/// The folder in view, and where its trail begins if not at This PC.
pub(crate) struct InView<'a> {
    pub folder: &'a Path,
    pub root: Option<&'a Path>,
}

pub(crate) struct PlacesTree {
    open: Branches,
    children: HashMap<PathBuf, Vec<Subfolder>>,
    queue: VecDeque<PathBuf>,
    // Tickets distinguish stale reads after collapse, refresh or a visibility change.
    loading: HashMap<PathBuf, u64>,
    running: usize,
    serial: u64,
    holds: HashMap<PathBuf, bool>,
    probing: bool,
    revision: u64,
    show_hidden: bool,
    options: TreeOptions,
    extra: Option<ExtraRoots>,
    reading_roots: bool,
    locations: Arc<Vec<Location>>,
    devices: Arc<[Location]>,
    cwd: PathBuf,
    root: Option<PathBuf>,
    revealing: bool,
    // Only the last deliberate disclosure may scroll the viewport once a
    // directory finishes loading. Refreshes and auto-expand have other anchors.
    expanding: Option<(Arc<Path>, PathBuf)>,
    rows: Arc<Rows>,
    dirty: bool,
}

impl PlacesTree {
    pub(crate) fn new(show_hidden: bool, options: TreeOptions) -> Self {
        let mut open = Branches::default();
        let computer = Path::new(THIS_PC_PLACE);
        open.expand(computer, computer);
        Self {
            open,
            children: HashMap::new(),
            queue: VecDeque::new(),
            loading: HashMap::new(),
            running: 0,
            serial: 0,
            holds: HashMap::new(),
            probing: false,
            revision: 0,
            show_hidden,
            options,
            extra: None,
            reading_roots: false,
            locations: Arc::default(),
            devices: Arc::default(),
            cwd: PathBuf::new(),
            root: None,
            revealing: false,
            expanding: None,
            rows: Arc::default(),
            dirty: true,
        }
    }

    pub(crate) fn rows(
        &mut self,
        locations: &Arc<Vec<Location>>,
        devices: &Arc<[Location]>,
        InView { folder: cwd, root }: InView,
        show_hidden: bool,
        options: TreeOptions,
        cx: &mut Context<Self>,
    ) -> Arc<Rows> {
        let options_changed = self.options != options;
        if self.show_hidden != show_hidden {
            self.show_hidden = show_hidden;
            self.children.clear();
            self.queue.clear();
            self.loading.clear();
            self.reset_probes();
            self.dirty = true;
        }
        if !Arc::ptr_eq(locations, &self.locations)
            || !Arc::ptr_eq(devices, &self.devices)
            || options_changed
        {
            self.locations = locations.clone();
            self.devices = devices.clone();
            self.options = options;
            self.dirty = true;
        }
        if (options.all || options.libraries) && self.extra.is_none() && !self.reading_roots {
            self.reading_roots = true;
            let task = shell::shell_worker(|| Ok(ExtraRoots::read()));
            cx.spawn(async move |this, cx| {
                let extra = shell::receive(task).await.unwrap_or_default();
                let _ = this.update(cx, |tree, cx| {
                    tree.reading_roots = false;
                    tree.extra = Some(extra);
                    tree.changed(cx);
                });
            })
            .detach();
        }
        if self.cwd != cwd || self.root.as_deref() != root || options_changed {
            self.cwd = cwd.into();
            self.root = root.map(Path::to_path_buf);
            self.dirty |= self.revealing || self.rows.reveal.is_some();
            self.revealing = options.expand && cwd.is_absolute() && !unbranched(cwd);
            self.expanding = None;
            self.dirty |= self.revealing;
        }
        if !self.dirty {
            return self.rows.clone();
        }
        self.dirty = false;
        let reveal = self.revealing.then(|| self.follow_path()).flatten();
        let mut rows = Vec::new();
        let locations = self.locations.clone();
        for location in locations.iter().filter(|l| l.section != Section::Drive) {
            let kind = match location.section {
                Section::Lead => Kind::Lead,
                Section::QuickAccess { .. } => Kind::Pin,
                Section::Tree => Kind::Root,
                Section::Drive => unreachable!(),
            };
            self.append(
                &mut rows,
                &location.path,
                &location.label,
                kind,
                location.section,
                0,
            );
        }
        if options.all
            && let Some(extra) = &self.extra
        {
            for path in [extra.desktop.as_deref(), extra.profile.as_deref()]
                .into_iter()
                .flatten()
            {
                let label = path.file_name().unwrap_or_default().to_string_lossy();
                self.append(&mut rows, path, &label, Kind::Root, Section::Tree, 0);
            }
        }
        if options.this_pc {
            let path = Path::new(THIS_PC_PLACE);
            let open = self.open.has(path, path);
            let drives = locations.iter().filter(|l| l.section == Section::Drive);
            rows.push(Row {
                root: path.into(),
                path: path.into(),
                label: tr(Text::ThisPc).into(),
                kind: Kind::ThisPc,
                section: Section::Tree,
                depth: 0,
                caret: !devices.is_empty() || drives.clone().next().is_some(),
                open,
                hidden: false,
            });
            if open {
                for device in devices.iter() {
                    self.append(
                        &mut rows,
                        &device.path,
                        &device.label,
                        Kind::Device,
                        device.section,
                        1,
                    );
                }
                for drive in drives {
                    self.append(
                        &mut rows,
                        &drive.path,
                        &drive.label,
                        Kind::Drive,
                        drive.section,
                        1,
                    );
                }
            }
        }
        if (options.libraries || options.all)
            && let Some(libraries) = self
                .extra
                .as_ref()
                .and_then(|extra| extra.libraries.as_deref())
        {
            self.append(
                &mut rows,
                libraries,
                tr(Text::Libraries),
                Kind::Root,
                Section::Tree,
                0,
            );
        }
        if options.network {
            self.append(
                &mut rows,
                Path::new(listing::NETWORK_PLACE),
                tr(Text::Network),
                Kind::Namespace,
                Section::Tree,
                0,
            );
        }
        if options.all {
            self.append(
                &mut rows,
                Path::new(listing::RECYCLE_PLACE),
                tr(Text::RecycleBin),
                Kind::Lead,
                Section::Tree,
                0,
            );
        }
        if listing::linux_available() {
            self.append(
                &mut rows,
                Path::new(listing::LINUX_PLACE),
                tr(Text::Linux),
                Kind::Namespace,
                Section::Tree,
                0,
            );
        }
        for row in rows.iter().filter(|r| r.open && r.kind != Kind::ThisPc) {
            if !self.children.contains_key(&row.path) {
                self.enqueue(&row.path);
            }
        }
        self.pump(cx);
        let mut rows = Rows::new(rows);
        if let Some((root, place)) = reveal {
            rows.reveal = rows.data.iter().position(|row| {
                row.root == root
                    && matches!(row.kind, Kind::Root | Kind::Branch | Kind::Drive)
                    && row.path == place
            });
        }
        if let Some((root, path)) = &self.expanding
            && !self.loading.contains_key(path)
        {
            if let Some(at) = rows
                .data
                .iter()
                .position(|row| row.open && &row.root == root && row.path == *path)
            {
                let depth = rows.data[at].depth;
                let children = rows.data[at + 1..]
                    .iter()
                    .take_while(|r| r.depth > depth)
                    .count();
                if children > 0 {
                    rows.expansion = Some((at, at + children));
                }
            }
            self.expanding = None;
        }
        self.rows = Arc::new(rows);
        self.rows.clone()
    }

    pub(crate) fn reveal_current(&mut self, cx: &mut Context<Self>) {
        if self.cwd.is_absolute() {
            self.revealing = true;
            self.changed(cx);
        } else if self.cwd == Path::new(THIS_PC_PLACE) {
            self.expand(Path::new(THIS_PC_PLACE), Path::new(THIS_PC_PLACE), cx);
        }
    }

    /// Follow the path through the children already read. Each new level
    /// schedules one ordinary tree read. No recursive scan, and no change
    /// to the user's "Expand to current folder" preference.
    fn follow_path(&mut self) -> Option<(Arc<Path>, PathBuf)> {
        let cwd = &self.cwd;
        let linux = Path::new(listing::LINUX_PLACE);
        let (scope, mut path) = if let Some(name) = listing::paths::wsl_distribution(cwd) {
            self.open.expand(linux, linux);
            let children = self.children.get(linux)?;
            let Some(distro) = children.iter().find(|child| {
                listing::paths::wsl_root(&child.path).is_some_and(|d| d.eq_ignore_ascii_case(name))
            }) else {
                self.revealing = false;
                return None;
            };
            (linux, distro.path.as_path())
        } else {
            let root = self
                .locations
                .iter()
                .filter(|loc| match loc.section {
                    Section::Drive => self.options.this_pc && self.root.is_none(),
                    Section::Tree => self.root.as_ref() == Some(&loc.path),
                    _ => false,
                })
                .filter(|loc| loc.path.is_absolute() && listing::paths::within(cwd, &loc.path))
                .max_by_key(|loc| loc.path.components().count())?;
            let scope = if root.section == Section::Drive {
                let pc = Path::new(THIS_PC_PLACE);
                self.open.expand(pc, pc);
                pc
            } else {
                root.path.as_path()
            };
            (scope, root.path.as_path())
        };
        // The tree may expose wsl.localhost while the user typed the wsl$ alias.
        let canonical;
        let cwd = if scope == linux {
            canonical = path.join(cwd.strip_prefix(cwd.ancestors().last()?).ok()?);
            canonical.as_path()
        } else {
            cwd.as_path()
        };
        let mut chain = cwd
            .ancestors()
            .take_while(|p| !listing::paths::looks_same(p, path))
            .collect::<Vec<_>>();
        while let Some(next) = chain.pop() {
            if self.children.get(path).is_some_and(Vec::is_empty) {
                self.revealing = false;
                break;
            }
            self.open.expand(scope, path);
            let Some(children) = self.children.get(path) else {
                break;
            };
            let Some(child) =
                match_component(next, children.iter().map(|child| child.path.as_path()))
            else {
                self.revealing = false;
                break;
            };
            path = child;
        }
        if listing::paths::looks_same(path, cwd) {
            self.revealing = false;
        }
        Some((scope.into(), path.into()))
    }

    fn append(
        &self,
        rows: &mut Vec<Row>,
        path: &Path,
        label: &str,
        kind: Kind,
        section: Section,
        depth: usize,
    ) {
        let branch = !matches!(kind, Kind::Lead | Kind::Pin);
        let caret = branch
            && (kind == Kind::Namespace
                || self
                    .children
                    .get(path)
                    .is_none_or(|children| !children.is_empty()));
        let root: Arc<Path> = if matches!(kind, Kind::Drive | Kind::Device) {
            Path::new(THIS_PC_PLACE)
        } else {
            path
        }
        .into();
        let open = caret && self.open.has(&root, path);
        rows.push(Row {
            root: root.clone(),
            path: path.into(),
            label: label.to_string().into(),
            kind,
            section,
            depth,
            caret,
            open,
            hidden: false,
        });
        if open {
            self.descendants(rows, &root, path, section, depth + 1);
        }
    }

    fn descendants(
        &self,
        rows: &mut Vec<Row>,
        root: &Arc<Path>,
        parent: &Path,
        section: Section,
        depth: usize,
    ) {
        let Some(children) = self.children.get(parent) else {
            return;
        };
        for child in children {
            let open = self.open.has(root, &child.path);
            let caret = self.children.get(&child.path).map_or_else(
                || open || listing::sources::in_libraries(&child.path),
                |v| !v.is_empty(),
            );
            rows.push(Row {
                root: root.clone(),
                path: child.path.clone(),
                label: child.name.clone().into(),
                kind: Kind::Branch,
                section,
                depth,
                caret,
                open: open && caret,
                hidden: child.hidden,
            });
            if open && caret {
                self.descendants(rows, root, &child.path, section, depth + 1);
            }
        }
    }

    pub(crate) fn toggle(&mut self, root: &Path, path: &Path, cx: &mut Context<Self>) {
        if self.open.has(root, path) {
            self.collapse(root, path, cx);
        } else {
            self.expand(root, path, cx);
        }
    }

    pub(crate) fn expand(&mut self, root: &Path, path: &Path, cx: &mut Context<Self>) {
        if self.open.expand(root, path) {
            self.expanding = Some((root.into(), path.into()));
            if self.children.get(path).is_some_and(Vec::is_empty) {
                self.children.remove(path);
            }
            self.changed(cx);
        }
    }

    pub(crate) fn collapse(&mut self, root: &Path, path: &Path, cx: &mut Context<Self>) {
        self.revealing = false;
        self.open.collapse(root, path, &self.rows);
        if self
            .expanding
            .as_ref()
            .is_some_and(|(scope, path)| !self.open.has(scope, path))
        {
            self.expanding = None;
        }
        self.children.retain(|k, _| self.open.anywhere(k));
        self.loading.retain(|k, _| self.open.anywhere(k));
        self.queue.retain(|k| self.open.anywhere(k));
        self.holds.retain(|k, _| {
            k == path || k.parent().is_some_and(|parent| self.open.anywhere(parent))
        });
        self.revision += 1;
        self.changed(cx);
    }

    pub(crate) fn refresh(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.holds.remove(path);
        if self.children.get(path).is_some_and(Vec::is_empty) {
            self.children.remove(path);
            self.changed(cx);
        }
        if self.open.anywhere(path) && path != Path::new(THIS_PC_PLACE) {
            self.loading.remove(path);
            self.queue.retain(|key| key != path);
            self.enqueue(path);
            self.pump(cx);
        }
    }
    fn enqueue(&mut self, path: &Path) {
        if self.loading.contains_key(path) {
            return;
        }
        self.serial += 1;
        self.loading.insert(path.into(), self.serial);
        self.queue.push_back(path.into());
    }

    fn pump(&mut self, cx: &mut Context<Self>) {
        while self.running < 2 {
            let Some(path) = self.queue.pop_front() else {
                break;
            };
            let Some(&ticket) = self.loading.get(&path) else {
                continue;
            };
            self.running += 1;
            let read = path.clone();
            let hidden = self.show_hidden;
            let task = shell::shell_worker(move || {
                Ok(match read.to_str() {
                    Some(listing::NETWORK_PLACE) => network::tree_children(network::Place::Network),
                    Some(listing::LINUX_PLACE) => network::tree_children(network::Place::Linux),
                    _ if listing::on_device(&read) => crate::volumes::device_folders(&read),
                    _ => listing::tree_children(&read, hidden),
                })
            });
            cx.spawn(async move |this, cx| {
                let children = shell::receive(task).await.unwrap_or_default();
                let _ = this.update(cx, |tree, cx| {
                    tree.running -= 1;
                    if tree.loading.get(&path) == Some(&ticket) {
                        tree.loading.remove(&path);
                        tree.holds.insert(path.clone(), !children.is_empty());
                        if children.is_empty() {
                            tree.open.empty(&path);
                        }
                        tree.children.insert(path, children);
                        tree.changed(cx);
                    }
                    tree.pump(cx);
                });
            })
            .detach();
        }
    }

    fn reset_probes(&mut self) {
        self.revision += 1;
        self.holds.clear();
    }

    /// Directories on removable servers or with offline content are
    /// enumerated only on an explicit expand.
    pub(crate) fn probe_visible<'a>(
        &mut self,
        rows: impl Iterator<Item = &'a Row>,
        cx: &mut Context<Self>,
    ) {
        if self.probing {
            return;
        }
        let mut pending = Vec::new();
        for row in rows {
            if row.kind == Kind::Branch
                && !row.caret
                && !is_library(&row.path)
                && !self.holds.contains_key(&row.path)
                && !self.children.contains_key(&row.path)
            {
                pending.push(row.path.clone());
            }
        }
        if pending.is_empty() {
            return;
        }
        let revision = self.revision;
        let hidden = self.show_hidden;
        self.probing = true;
        let task = shell::shell_worker(move || {
            let visibility = listing::Visibility::new(hidden);
            Ok(pending
                .into_iter()
                .map(|path| {
                    let holds = !crate::shell::content::local_drive(&path)
                        || std::fs::symlink_metadata(&path)
                            .is_ok_and(|m| !crate::shell::content::readable(&m))
                        || listing::holds_folders(&path, visibility);
                    (path, holds)
                })
                .collect::<Vec<_>>())
        });
        cx.spawn(async move |this, cx| {
            let result = shell::receive(task).await;
            let _ = this.update(cx, |tree, cx| {
                tree.probing = false;
                if tree.revision == revision
                    && let Ok(holds) = result
                {
                    tree.holds.extend(holds);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn expandable(&self, row: &Row) -> bool {
        row.caret || (row.kind == Kind::Branch && self.holds.get(&row.path) == Some(&true))
    }
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        cx.notify();
    }
}

pub(crate) use crate::listing::sources::library_file as is_library;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn revealing_a_typed_path_respects_case_sensitive_siblings() {
        let candidates = [Path::new(r"D:\Reports\Nov"), Path::new(r"D:\Reports\NOV")];
        assert_eq!(
            match_component(Path::new(r"d:\reports\NOV"), candidates),
            Some(candidates[1])
        );
        assert_eq!(
            match_component(Path::new(r"d:\reports\nov"), candidates),
            None
        );
        assert_eq!(
            match_component(Path::new(r"D:/REPORTS/nov"), [candidates[0]]),
            Some(candidates[0])
        );
    }
}
