pub(crate) mod folders;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{OnceLock, mpsc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::folder_views::FolderView;
use crate::listing::{SortColumn, SortSpec};
use crate::windows_ui::Placement;

const SETTINGS_FILE: &str = "preferences.txt";
const LOCK_FILE: &str = "preferences.lock";
const VERSION: &str = "1";
const MAX_TABS: usize = 64;
const MAX_PATH_UNITS: usize = 32_767;
const MAX_BYTES: u64 = 16 * 1024 * 1024;

use crate::splitter::Pane;
pub(crate) use crate::splitter::Side;

/// View preferences are local to RSExplorer. Explorer flags supply initial values only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TreeOptions {
    pub this_pc: bool,
    pub network: bool,
    pub libraries: bool,
    pub all: bool,
    pub expand: bool,
}

impl Default for TreeOptions {
    fn default() -> Self {
        Self {
            this_pc: true,
            network: true,
            libraries: false,
            all: crate::listing::explorer_flag("NavPaneShowAllFolders"),
            expand: crate::listing::expand_to_current_folder(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TreeOption {
    ThisPc,
    Network,
    Libraries,
    All,
    Expand,
}

impl TreeOptions {
    pub(crate) fn value(&mut self, option: TreeOption) -> &mut bool {
        match option {
            TreeOption::ThisPc => &mut self.this_pc,
            TreeOption::Network => &mut self.network,
            TreeOption::Libraries => &mut self.libraries,
            TreeOption::All => &mut self.all,
            TreeOption::Expand => &mut self.expand,
        }
    }
    const KEYS: [(&'static str, TreeOption); 5] = [
        ("tree_pc", TreeOption::ThisPc),
        ("tree_network", TreeOption::Network),
        ("tree_libraries", TreeOption::Libraries),
        ("tree_all", TreeOption::All),
        ("tree_expand", TreeOption::Expand),
    ];
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Layout {
    pub(crate) tree: TreeOptions,
    pub(crate) compact: bool,
    pub(crate) checkboxes: bool,
    pub(crate) side: Side,
    preview_button: bool,
    pub(crate) panes: crate::splitter::Preferences,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            tree: TreeOptions::default(),
            compact: crate::listing::explorer_flag("UseCompactMode"),
            checkboxes: crate::listing::explorer_flag("AutoCheckSelect"),
            side: Side::Closed,
            preview_button: false,
            panes: Default::default(),
        }
    }
}

impl Layout {
    pub(crate) fn toggle(&mut self, pane: Side) {
        self.preview_button = pane == Side::Preview;
        self.side = if self.side == pane {
            Side::Closed
        } else {
            pane
        };
    }
    pub(crate) fn preview_button(self) -> bool {
        self.side == Side::Preview || (self.side == Side::Closed && self.preview_button)
    }
    pub(crate) fn details_visible(self) -> bool {
        self.side == Side::Details
    }
    pub(crate) fn preview_visible(self) -> bool {
        self.side == Side::Preview
    }

    fn decode_value(&mut self, key: &str, value: &str) {
        if let Some((_, option)) = TreeOptions::KEYS.into_iter().find(|(name, _)| *name == key) {
            if let Ok(value) = value.parse() {
                *self.tree.value(option) = value;
            }
            return;
        }
        let width = || {
            value
                .parse::<f32>()
                .ok()
                .filter(|w| w.is_finite() && *w > 0.)
        };
        match key {
            "compact" => self.compact = value.parse().unwrap_or(self.compact),
            "checkboxes" => self.checkboxes = value.parse().unwrap_or(self.checkboxes),
            "preview_button" => self.preview_button = value == "true",
            "navigation_hidden" => self.panes.hidden = value == "true",
            "pane_priority" => {
                self.panes.priority = match value {
                    "rail" => Some(Pane::Rail),
                    "details" => Some(Pane::Details),
                    "preview" => Some(Pane::Preview),
                    _ => None,
                }
            }
            "side" => {
                self.side = match value {
                    "details" => Side::Details,
                    "preview" => Side::Preview,
                    _ => Side::Closed,
                }
            }
            "rail_width" => {
                if let Some(w) = width() {
                    self.panes.set_rail(w);
                }
            }
            "details_width" | "preview_width" => {
                if let Some(w) = width() {
                    self.panes.set_side(w, key == "details_width");
                }
            }
            _ => {}
        }
    }

    fn append(&self, data: &mut String) {
        for (name, option) in TreeOptions::KEYS {
            let mut tree = self.tree;
            let _ = writeln!(data, "{name}={}", tree.value(option));
        }
        let side = match self.side {
            Side::Closed => "closed",
            Side::Details => "details",
            Side::Preview => "preview",
        };
        let _ = writeln!(
            data,
            "compact={}\ncheckboxes={}\nnavigation_hidden={}\nside={side}",
            self.compact, self.checkboxes, self.panes.hidden
        );
        let _ = writeln!(data, "preview_button={}", self.preview_button);
        if let Some(pane) = self.panes.priority {
            let which = match pane {
                Pane::Rail => "rail",
                Pane::Details => "details",
                Pane::Preview => "preview",
            };
            let _ = writeln!(data, "pane_priority={which}");
        }
        for (key, width) in [
            ("rail", self.panes.rail),
            ("details", self.panes.details),
            ("preview", self.panes.preview),
        ] {
            if let Some(w) = width {
                let _ = writeln!(data, "{key}_width={w}");
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Preferences {
    folders: folders::Book,
    results: folders::Book,
    pub(crate) layout: Layout,
    pub(crate) tabs: Vec<PathBuf>,
    pub(crate) active_tab: usize,
    pub(crate) show_hidden: bool,
    pub(crate) show_file_extensions: bool,
    welcome_complete: bool,
    pub(crate) automatic_updates: bool,
    pub(crate) update_proxy: bool,
    pub(crate) sort: SortSpec,
    pub(crate) folder_view: FolderView,
    pub(crate) window: Option<Placement>,
}

#[derive(Clone, Copy)]
pub(crate) struct DisplaySettings {
    pub(crate) layout: Layout,
    pub(crate) sort: SortSpec,
    pub(crate) show_hidden: bool,
    pub(crate) show_file_extensions: bool,
    pub(crate) folder_view: FolderView,
}

impl From<&Preferences> for DisplaySettings {
    fn from(prefs: &Preferences) -> Self {
        Self {
            layout: prefs.layout,
            sort: prefs.sort,
            show_hidden: prefs.show_hidden,
            show_file_extensions: prefs.show_file_extensions,
            folder_view: prefs.folder_view,
        }
    }
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            layout: Layout::default(),
            tabs: Vec::new(),
            folders: folders::Book::default(),
            results: folders::Book::default(),
            active_tab: 0,
            // No stored preferences yet: mirror File Explorer's own "Hidden items" switch.
            show_hidden: crate::listing::explorer_shows_hidden(),
            show_file_extensions: !crate::listing::explorer_flag("HideFileExt"),
            welcome_complete: false,
            automatic_updates: false,
            update_proxy: false,
            sort: SortSpec::default(),
            folder_view: FolderView::default(),
            window: None,
        }
    }
}

/// Loads preferences without accessing the saved directories.
pub(crate) fn load() -> Preferences {
    crate::cache::profile()
        .and_then(|directory| read_preferences(&directory.join(SETTINGS_FILE)).ok())
        .unwrap_or_default()
}

pub(crate) fn save_layout(layout: Layout) {
    enqueue(Change::Layout(layout));
}

pub(crate) fn save_tabs(mut tabs: Vec<PathBuf>, active_tab: usize) {
    let active_tab = active_tab.min(tabs.len().saturating_sub(1));
    let first_tab = active_tab.saturating_sub(MAX_TABS - 1);
    tabs.drain(..first_tab);
    tabs.truncate(MAX_TABS);
    enqueue(Change::Tabs(tabs, active_tab - first_tab));
}

pub(crate) fn save_show_hidden(show_hidden: bool) {
    enqueue(Change::ShowHidden(show_hidden));
}

pub(crate) fn save_show_file_extensions(show_file_extensions: bool) {
    enqueue(Change::ShowFileExtensions(show_file_extensions));
}

pub(crate) fn save_automatic_updates(automatic: bool) {
    enqueue(Change::AutomaticUpdates(automatic));
}

pub(crate) fn save_update_proxy(proxy: bool) {
    enqueue(Change::UpdateProxy(proxy));
}

pub(crate) fn save_window(place: Placement) {
    enqueue(Change::Window(place));
}

static WELCOME_DUE: AtomicBool = AtomicBool::new(false);

pub(crate) fn init(prefs: &Preferences) {
    WELCOME_DUE.store(!prefs.welcome_complete, Ordering::Relaxed);
}

pub(crate) fn welcome_due() -> bool {
    WELCOME_DUE.load(Ordering::Relaxed)
}

/// Only a normal launch restores the session. Requests for a specific
/// folder, Win+E and background launches leave the first-run offer intact.
/// Claim it once even if two windows arrive before the writer runs.
pub(crate) fn take_welcome(restore_session: bool) -> bool {
    if !restore_session || !WELCOME_DUE.swap(false, Ordering::Relaxed) {
        return false;
    }
    // Closing the window without pressing Start browsing still counts as a visit.
    enqueue(Change::WelcomeComplete);
    true
}

/// Waits for queued writes at shutdown, after the UI event loop exits.
pub(crate) fn flush() {
    if let Some(Some(writer)) = WRITER.get() {
        let _ = wait_for_writes(writer);
    }
}

enum Change {
    Layout(Layout),
    Tabs(Vec<PathBuf>, usize),
    ShowHidden(bool),
    ShowFileExtensions(bool),
    AutomaticUpdates(bool),
    UpdateProxy(bool),
    Window(Placement),
    WelcomeComplete,
    Folder(PathBuf, folders::View),
    Results(PathBuf, folders::View),
}

type ColumnResult = Result<(), String>;

struct SharedColumns {
    path: PathBuf,
    bag: String,
    fields: Vec<crate::shell::view_settings::SavedColumn>,
    done: futures_channel::oneshot::Sender<ColumnResult>,
}

enum Request {
    Save(Change),
    ExplorerColumns(SharedColumns),
    Flush(mpsc::Sender<()>),
}

#[derive(Default)]
struct Updates {
    layout: Option<Layout>,
    tabs: Option<(Vec<PathBuf>, usize)>,
    show_hidden: Option<bool>,
    show_file_extensions: Option<bool>,
    automatic_updates: Option<bool>,
    update_proxy: Option<bool>,
    window: Option<Placement>,
    welcome_complete: bool,
    folders: folders::Book,
    results: folders::Book,
}

static WRITER: OnceLock<Option<mpsc::Sender<Request>>> = OnceLock::new();

fn writer() -> Option<&'static mpsc::Sender<Request>> {
    WRITER
        .get_or_init(|| {
            start_writer(crate::cache::profile()?)
                .inspect_err(report_write_error)
                .ok()
        })
        .as_ref()
}

fn enqueue(change: Change) {
    if let Some(writer) = writer() {
        let _ = writer.send(Request::Save(change));
    }
}

static COLUMN_WRITES: AtomicU64 = AtomicU64::new(0);

pub(crate) fn save_explorer_columns(
    path: PathBuf,
    bag: String,
    fields: Vec<crate::shell::view_settings::SavedColumn>,
) -> Option<futures_channel::oneshot::Receiver<ColumnResult>> {
    let writer = writer()?;
    let (done, result) = futures_channel::oneshot::channel();
    COLUMN_WRITES.fetch_add(1, Ordering::SeqCst);
    if writer
        .send(Request::ExplorerColumns(SharedColumns {
            path,
            bag,
            fields,
            done,
        }))
        .is_err()
    {
        COLUMN_WRITES.fetch_sub(1, Ordering::SeqCst);
        return None;
    }
    Some(result)
}

/// A listing started right after a column edit must read the newly saved layout.
/// Called from the listing worker, never from a render or input handler.
fn finish_column_writes() {
    if COLUMN_WRITES.load(Ordering::SeqCst) != 0 {
        flush();
    }
}

fn start_writer(directory: PathBuf) -> io::Result<mpsc::Sender<Request>> {
    let (writer, requests) = mpsc::channel();
    thread::Builder::new()
        .name(String::from("rsexplorer-preferences"))
        .spawn(move || {
            while let Ok(first) = requests.recv() {
                let mut pending = Updates::default();
                let mut request = first;
                loop {
                    match request {
                        Request::Save(Change::Layout(layout)) => pending.layout = Some(layout),
                        Request::Save(Change::Tabs(tabs, active)) => {
                            pending.tabs = Some((tabs, active));
                        }
                        Request::Save(Change::ShowHidden(show_hidden)) => {
                            pending.show_hidden = Some(show_hidden);
                        }
                        Request::Save(Change::ShowFileExtensions(show_file_extensions)) => {
                            pending.show_file_extensions = Some(show_file_extensions);
                        }
                        Request::Save(Change::AutomaticUpdates(automatic)) => {
                            pending.automatic_updates = Some(automatic);
                        }
                        Request::Save(Change::UpdateProxy(proxy)) => {
                            pending.update_proxy = Some(proxy);
                        }
                        Request::Save(Change::Window(place)) => pending.window = Some(place),
                        Request::Save(Change::WelcomeComplete) => pending.welcome_complete = true,
                        Request::Save(Change::Folder(path, view)) => {
                            pending.folders.set(path, view)
                        }
                        Request::Save(Change::Results(path, view)) => {
                            pending.results.set(path, view)
                        }
                        Request::ExplorerColumns(SharedColumns {
                            path,
                            bag,
                            fields,
                            done,
                        }) => {
                            let result =
                                crate::shell::view_settings::save_columns(&path, &bag, &fields);
                            COLUMN_WRITES.fetch_sub(1, Ordering::SeqCst);
                            let _ = done.send(result);
                        }
                        Request::Flush(notify) => {
                            persist(&directory, std::mem::take(&mut pending));
                            let _ = notify.send(());
                        }
                    }
                    // Coalesce live drags of dividers and windows. Flush still wakes the writer
                    // immediately.
                    let next = if pending.layout.is_some()
                        || pending.window.is_some()
                        || !pending.folders.empty()
                    {
                        requests.recv_timeout(Duration::from_millis(125)).ok()
                    } else {
                        requests.try_recv().ok()
                    };
                    let Some(next) = next else {
                        break;
                    };
                    request = next;
                }
                persist(&directory, pending);
            }
        })?;
    Ok(writer)
}

fn wait_for_writes(writer: &mpsc::Sender<Request>) -> bool {
    let (notify, finished) = mpsc::channel();
    writer.send(Request::Flush(notify)).is_ok()
        && finished.recv_timeout(Duration::from_secs(2)).is_ok()
}

fn persist(directory: &Path, updates: Updates) {
    if let Err(error) = write_updates(directory, updates) {
        report_write_error(&error);
    }
}

fn report_write_error(error: &io::Error) {
    crate::log::line(format_args!("could not save preferences: {error}"));
}

fn write_updates(directory: &Path, updates: Updates) -> io::Result<()> {
    if updates.layout.is_none()
        && updates.tabs.is_none()
        && updates.show_hidden.is_none()
        && updates.show_file_extensions.is_none()
        && updates.automatic_updates.is_none()
        && updates.update_proxy.is_none()
        && updates.window.is_none()
        && !updates.welcome_complete
        && updates.folders.empty()
        && updates.results.empty()
    {
        return Ok(());
    }
    fs::create_dir_all(directory)?;
    // The lock stays on a separate file whose identity survives settings replacement.
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(LOCK_FILE))?;
    lock.lock()?;

    let path = directory.join(SETTINGS_FILE);
    let current = read_preferences(&path)?;
    let mut updated = current.clone();
    if let Some(layout) = updates.layout {
        updated.layout = layout;
    }
    if let Some((tabs, active_tab)) = updates.tabs {
        updated.tabs = tabs;
        updated.active_tab = active_tab;
    }
    if let Some(show_hidden) = updates.show_hidden {
        updated.show_hidden = show_hidden;
    }
    if let Some(show_file_extensions) = updates.show_file_extensions {
        updated.show_file_extensions = show_file_extensions;
    }
    if let Some(automatic) = updates.automatic_updates {
        updated.automatic_updates = automatic;
    }
    if let Some(proxy) = updates.update_proxy {
        updated.update_proxy = proxy;
    }
    if updates.window.is_some() {
        updated.window = updates.window;
    }
    updated.welcome_complete |= updates.welcome_complete;
    updated.folders.merge(updates.folders);
    updated.results.merge(updates.results);
    if updated != current {
        replace_file(&path, encode(&updated).as_bytes())?;
    }
    Ok(())
}

fn read_preferences(path: &Path) -> io::Result<Preferences> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Preferences::default());
        }
        Err(error) => return Err(error),
    };
    let length = file.metadata()?.len();
    if length > MAX_BYTES {
        return Err(oversized_file());
    }
    let mut data = Vec::with_capacity(length as usize);
    file.take(MAX_BYTES + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_BYTES {
        return Err(oversized_file());
    }
    decode(&String::from_utf8_lossy(&data))
}

fn decode(text: &str) -> io::Result<Preferences> {
    let mut lines = text.lines();
    match lines.next().and_then(|line| line.strip_prefix("version=")) {
        Some(VERSION) => {}
        Some(version)
            if !version.is_empty() && version.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            // An older RSExplorer can start with defaults while leaving a newer file intact.
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unsupported preferences version",
            ));
        }
        _ => return Ok(Preferences::default()),
    }

    let mut preferences = Preferences::default();
    let mut tabs = Vec::new();
    for (key, value) in lines.filter_map(|line| line.split_once('=')) {
        match (key, value) {
            ("active_tab", value) => preferences.active_tab = value.parse().unwrap_or_default(),
            ("show_hidden", "true") => preferences.show_hidden = true,
            ("show_hidden", "false") => preferences.show_hidden = false,
            ("show_file_extensions", "true") => preferences.show_file_extensions = true,
            ("show_file_extensions", "false") => preferences.show_file_extensions = false,
            ("welcome_complete", "true") => preferences.welcome_complete = true,
            ("automatic_updates", "true") => preferences.automatic_updates = true,
            ("update_proxy", "true") => preferences.update_proxy = true,
            ("sort_column", id) => {
                if let Some(field) = SortColumn::parse(id) {
                    preferences.sort.column = field;
                }
            }
            ("sort_descending", "true") => preferences.sort.descending = true,
            ("sort_descending", "false") => preferences.sort.descending = false,
            ("folder_view", id) => {
                if let Some(mode) = FolderView::parse(id) {
                    preferences.folder_view = mode;
                }
            }
            ("window", place) => preferences.window = place.parse().ok(),
            ("folder", data) => {
                preferences.folders.decode_line(data);
            }
            ("results", data) => {
                preferences.results.decode_line(data);
            }
            ("tab", value) if tabs.len() < MAX_TABS => tabs.push(decode_path(value)),
            _ => preferences.layout.decode_value(key, value),
        }
    }

    // Keep the selected path when preceding records are malformed. If the
    // selected record is malformed, select the following tab or the last tab.
    let surviving_before_active = tabs.iter().take(preferences.active_tab).flatten().count();
    preferences.tabs = tabs.into_iter().flatten().collect();
    preferences.active_tab = surviving_before_active.min(preferences.tabs.len().saturating_sub(1));
    Ok(preferences)
}

fn encode(preferences: &Preferences) -> String {
    let sort_column = preferences.sort.column.id();
    let folder_view = preferences.folder_view.id();
    let mut data = format!(
        "version={VERSION}\nactive_tab={}\nshow_hidden={}\nshow_file_extensions={}\nsort_column={sort_column}\nsort_descending={}\nfolder_view={folder_view}\n",
        preferences.active_tab,
        preferences.show_hidden,
        preferences.show_file_extensions,
        preferences.sort.descending,
    );
    let _ = writeln!(data, "welcome_complete={}", preferences.welcome_complete);
    let _ = writeln!(data, "automatic_updates={}", preferences.automatic_updates);
    let _ = writeln!(data, "update_proxy={}", preferences.update_proxy);
    if let Some(place) = &preferences.window {
        let _ = writeln!(data, "window={place}");
    }
    preferences.layout.append(&mut data);
    preferences.folders.append("folder", &mut data);
    preferences.results.append("results", &mut data);
    for tab in &preferences.tabs {
        data.push_str("tab=");
        // Hex-encoded UTF-16 preserves even Windows paths with unpaired surrogates.
        for unit in tab.as_os_str().encode_wide() {
            let _ = write!(data, "{unit:04x}");
        }
        data.push('\n');
    }
    data
}

fn oversized_file() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "preferences file is too large")
}

fn decode_path(value: &str) -> Option<PathBuf> {
    if value.len() > MAX_PATH_UNITS * 4
        || !value.len().is_multiple_of(4)
        || !value.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    let units = (0..value.len())
        .step_by(4)
        .map(|start| u16::from_str_radix(&value[start..start + 4], 16).ok())
        .collect::<Option<Vec<_>>>()?;
    if units.contains(&0) {
        return None;
    }
    let path = PathBuf::from(OsString::from_wide(&units));
    (path.is_absolute()
        || path == Path::new(crate::places_tree::THIS_PC_PLACE)
        || path == Path::new(crate::settings_page::LOCATION)
        || crate::listing::namespace_name(&path).is_some())
    .then_some(path)
}

fn replace_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    if contents.len() as u64 > MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "preferences file is too large",
        ));
    }
    let temporary = path.with_extension(format!("{}.tmp", unique_suffix()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let written = file.write_all(contents).and_then(|()| file.sync_all());
    drop(file);

    // Same-directory rename atomically replaces the old settings file on Windows.
    let replaced = written.and_then(|()| fs::rename(&temporary, path));
    if replaced.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    replaced
}

fn unique_suffix() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("{}-{}-{sequence}", std::process::id(), now.as_nanos())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_settings_survive_while_session_paths_round_trip() {
        let mut original = Preferences::default();
        original.layout.toggle(Side::Preview);
        original.layout.toggle(Side::Details);
        original.layout.compact = true;
        original.layout.checkboxes = true;
        original.layout.panes.set_side(338.5, true);
        original.layout.panes.set_side(229., false);
        original.layout.panes.set_rail(275.);
        original.layout.panes.priority = Some(Pane::Details);
        original.layout.panes.hidden = true;
        original.tabs = vec![
            PathBuf::from(crate::listing::HOME_PLACE),
            PathBuf::from(r"C:\Música"),
            PathBuf::from(crate::settings_page::LOCATION),
        ];
        original.active_tab = 2;
        original.window = "one 12.5 8 640 480 true".parse().ok();
        assert!(original.window.is_some());
        original.welcome_complete = true;
        let decoded = decode(&encode(&original)).unwrap();
        assert_eq!(decoded, original);
        assert!(decoded.layout.details_visible());
        assert!(!decoded.layout.preview_visible());
    }

    #[test]
    fn welcome_is_once_per_profile_and_does_not_overwrite_tabs() {
        let old = decode("version=1\nwindows_icons=false\n").unwrap();
        assert!(!encode(&old).contains("windows_icons"));
        assert!(!old.welcome_complete);
        let dir = std::env::temp_dir().join(format!("rsexplorer-setup-{}", unique_suffix()));
        let path = dir.join(SETTINGS_FILE);
        let writer = start_writer(dir.clone()).unwrap();
        let send = |change| writer.send(Request::Save(change)).unwrap();
        send(Change::Tabs(vec![PathBuf::from(r"C:\Music")], 0));
        assert!(wait_for_writes(&writer));
        assert!(!read_preferences(&path).unwrap().welcome_complete);
        send(Change::WelcomeComplete);
        send(Change::ShowHidden(true));
        assert!(wait_for_writes(&writer));
        let saved = read_preferences(&path).unwrap();
        assert!(saved.welcome_complete && saved.show_hidden);
        assert_eq!(saved.tabs, [PathBuf::from(r"C:\Music")]);
        drop(writer);
        fs::remove_file(path).unwrap();
        fs::remove_file(dir.join(LOCK_FILE)).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn old_settings_and_non_finite_widths_are_safe() {
        let p = decode("version=1\nside=preview\nrail_width=-2\ndetails_width=NaN\npreview_width=inf\nshow_hidden=false\n").unwrap();
        assert_eq!(p.layout.panes, crate::splitter::Preferences::default());
        assert!(p.layout.preview_visible());
        assert!(!p.show_hidden);
    }
}
