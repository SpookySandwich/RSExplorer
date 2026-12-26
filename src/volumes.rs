use crate::locale::{Text, tr, trf};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf, Prefix},
    sync::Arc,
    thread,
};

use futures_channel::oneshot;
use gpui::{
    App, AppContext, Context, Entity, FocusHandle, Global, InteractiveElement, IntoElement,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    WeakEntity, Window, div, px, rgb,
};
use windows::{
    Win32::{
        Storage::FileSystem::{
            GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
        },
        UI::Shell::{
            IShellItem2, SHCreateItemFromParsingName, SHFILEINFOW, SHGFI_DISPLAYNAME,
            SHGFI_TYPENAME, SHGetFileInfoW,
        },
    },
    core::PCWSTR,
};

use crate::{
    app::{Command, RSExplorer},
    details::format_size,
    fluent::Theme,
    folder_views::{FolderView, flow::TileKind},
    item_view::{ContentField, Meter},
    listing::{Location, NaturalName, Section, SortSpec},
    page::{
        grid::{self, Opening, Usual},
        items::{self, Collection, Items, Target},
        shell::{self, receive, shell_worker},
    },
    shell::{
        columns::{self, Column, Value as Cell},
        folder,
    },
    shell_icons::{IconKey, IconSize},
};

struct SharedVolumes(Entity<Volumes>);

impl Global for SharedVolumes {}

#[derive(Default)]
pub(crate) struct Volumes {
    pc_name: Option<SharedString>,
    drives: BTreeMap<u8, Drive>,
    /// What This PC has without a letter, such as a phone.
    devices: Vec<Drive>,
    /// Those the navigation pane lists.
    listed: Arc<[Location]>,
    finding: bool,
    probing: BTreeSet<u8>,
    generation: u64,
    enumerating: bool,
    enumeration_failed: bool,
}

impl Volumes {
    pub(crate) fn shared(cx: &mut App) -> Entity<Self> {
        if let Some(shared) = cx.try_global::<SharedVolumes>() {
            return shared.0.clone();
        }
        let volumes = cx.new(|cx| {
            let mut volumes = Self::default();
            // Which drives exist is a bitmask Windows answers at once, so it is read here rather
            // than on a worker: the page opens with its drives and their kept labels, instead of
            // "Finding drives…" and then a rewrite. Only the volumes themselves are probed off
            // the frame, since a slow or missing drive can stall.
            volumes.finish_enumeration(unsafe { GetLogicalDrives() }, cx);
            volumes
        });
        crate::window_cache::set(cx, SharedVolumes(volumes.clone()));
        volumes
    }

    pub(crate) fn label(&self, root: &Path) -> SharedString {
        let Some(letter) = drive_letter(root) else {
            return root.to_string_lossy().into_owned().into();
        };
        self.drives
            .get(&letter)
            .map_or_else(|| letter_label(letter).into(), |drive| drive.label.clone())
    }

    /// The name Explorer gives a place in its tab, its search box and its trail: a folder's
    /// own name, a drive's volume label with its letter, or the namespace a place stands for.
    pub(crate) fn place_name(&self, path: &Path) -> SharedString {
        if let Some(name) = crate::listing::paths::wsl_root(path) {
            return name.to_string_lossy().into_owned().into();
        }
        if path == Path::new(crate::places_tree::THIS_PC_PLACE)
            && let Some(custom) = &self.pc_name
        {
            return custom.clone();
        }
        if let Some(name) = crate::listing::namespace_name(path) {
            return name.into();
        }
        if let Some(name) = crate::listing::names::of(path) {
            return name.into();
        }
        if crate::listing::sources::in_libraries(path)
            && let Some(stem) = path.file_stem()
        {
            return stem.to_string_lossy().into_owned().into();
        }
        match path.file_name() {
            Some(name) if !name.is_empty() => name.to_string_lossy().into_owned().into(),
            _ => self.label(path),
        }
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.enumerating {
            return;
        }
        self.generation += 1;
        self.enumerating = true;
        self.enumeration_failed = false;
        let task = cx.background_spawn(async { unsafe { GetLogicalDrives() } });
        cx.spawn(async move |this, cx| {
            let mask = task.await;
            let _ = this.update(cx, |volumes, cx| volumes.finish_enumeration(mask, cx));
        })
        .detach();
        cx.notify();
    }

    fn finish_enumeration(&mut self, mask: u32, cx: &mut Context<Self>) {
        let generation = self.generation;
        let name = cx.background_spawn(async {
            crate::shell::labels::Label::read(Path::new(crate::places_tree::THIS_PC_PLACE))
                .map(|name| SharedString::from(name.text().to_owned()))
        });
        cx.spawn(async move |this, cx| {
            let Some(name) = name.await else { return };
            let _ = this.update(cx, |state, cx| {
                if state.generation == generation && state.pc_name.as_ref() != Some(&name) {
                    state.pc_name = Some(name);
                    cx.notify();
                }
            });
        })
        .detach();
        self.enumerating = false;
        self.enumeration_failed = mask == 0;
        if !self.enumeration_failed {
            let is_present = |letter: u8| mask & (1 << (letter - b'A')) != 0;
            self.drives.retain(|&letter, _| is_present(letter));
            for letter in (b'A'..=b'Z').filter(|&letter| is_present(letter)) {
                self.drives
                    .entry(letter)
                    .or_insert_with(|| Drive::new(letter));
                self.probe(letter, cx);
            }
        }
        self.find_devices(cx);
        cx.notify();
    }

    /// The devices for the navigation pane, in the order of This PC.
    pub(crate) fn listed(&self) -> Arc<[Location]> {
        self.listed.clone()
    }

    /// What is connected beside the drives. A phone can take seconds to answer.
    fn find_devices(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.finding, true) {
            return;
        }
        let task = shell_worker(|| {
            let _apartment = crate::shell::Apartment::ole()?;
            devices()
        });
        cx.spawn(async move |this, cx| {
            let found = receive(task).await;
            let _ = this.update(cx, |volumes, cx| {
                volumes.finding = false;
                // What answered before stays if the Shell cannot say what is connected now.
                let Ok(devices) = found else {
                    return;
                };
                let listed: Vec<_> = devices
                    .iter()
                    .filter(|device| crate::listing::on_device(&device.root))
                    .map(|device| Location {
                        label: device.label.to_string(),
                        path: device.root.clone(),
                        section: Section::Drive,
                    })
                    .collect();
                let same = |a: &Location, b: &Location| a.label == b.label && a.path == b.path;
                if !(listed.len() == volumes.listed.len()
                    && listed.iter().zip(&*volumes.listed).all(|(a, b)| same(a, b)))
                {
                    volumes.listed = listed.into();
                }
                volumes.devices = devices;
                cx.notify();
            });
        })
        .detach();
    }

    fn probe(&mut self, letter: u8, cx: &mut Context<Self>) {
        // Keep a single worker per root across refreshes. A disconnected network drive can stall.
        if !self.probing.insert(letter) {
            return;
        }
        let generation = self.generation;
        let (sender, receiver) = oneshot::channel();
        let _ = thread::Builder::new()
            .name(format!("RSExplorer drive {}", char::from(letter)))
            .spawn(move || {
                let _ = sender.send(probe_drive(letter));
            });
        cx.spawn(async move |this, cx| {
            let details = receiver.await.unwrap_or_default();
            let _ = this.update(cx, |volumes, cx| {
                volumes.probing.remove(&letter);
                if generation != volumes.generation {
                    // If this root survived refresh, probe it again for the current generation.
                    if !volumes.enumerating
                        && !volumes.enumeration_failed
                        && volumes.drives.contains_key(&letter)
                    {
                        volumes.probe(letter, cx);
                    }
                    return;
                }
                if let Some(drive) = volumes.drives.get_mut(&letter) {
                    let label = details.label.unwrap_or_else(|| letter_label(letter));
                    remember_label(letter, &label);
                    drive.label = label.into();
                    drive.capacity = details.capacity;
                    drive.kind = details.kind;
                    drive.filesystem = details.filesystem;
                    drive.category = details.category;
                    drive.cells = details.cells;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

/// What This PC is grouped by when it goes by type.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Category {
    Folder,
    #[default]
    Device,
    Network,
}

#[derive(Clone)]
struct Drive {
    kind: std::sync::Arc<str>,
    filesystem: SharedString,
    /// The path of a drive, or the name the Shell has for something without one.
    root: PathBuf,
    label: SharedString,
    capacity: Option<Capacity>,
    category: Category,
    /// Its name can be edited.
    renames: bool,
    cells: Cells,
}

/// What the Shell says in each column of This PC.
type Cells = std::sync::Arc<[Option<Cell>]>;

const TYPE: usize = 1;
const TOTAL: usize = 2;
const FREE: usize = 3;

const USUAL: Usual = Usual {
    mode: FolderView::Tiles,
    sort: 0,
    group: Some(TYPE),
};

/// The columns are the folder's own and do not change. Only a worker may ask, as the Shell does
/// not always answer at once.
fn columns() -> &'static [Column] {
    static COLUMNS: std::sync::OnceLock<Vec<Column>> = std::sync::OnceLock::new();
    COLUMNS.get_or_init(|| {
        let Ok(_apartment) = crate::shell::Apartment::ole() else {
            return Vec::new();
        };
        folder::bind(PLACE.as_ref(), tr(Text::ThisPc))
            .map(|folder| columns::all(&folder))
            .unwrap_or_default()
    })
}

const PLACE: &str = "shell:MyComputerFolder";

fn cells(item: &IShellItem2) -> Cells {
    columns().iter().map(|column| column.words(item)).collect()
}

/// The folders on a phone or a camera, for the navigation pane.
pub(crate) fn device_folders(path: &Path) -> Vec<crate::listing::Subfolder> {
    use windows::Win32::UI::Shell::SHCONTF_FOLDERS;
    let mut folders = Vec::new();
    // A phone that is locked or was just unplugged has nothing to show.
    let _ = folder::enumerate(
        path.as_os_str(),
        "a device",
        SHCONTF_FOLDERS.0,
        |parent, id| {
            let child = folder::Child {
                folder: parent,
                pidl: id.0,
            };
            if let (Some(path), Some(name)) = (child.path(), child.name()) {
                folders.push(crate::listing::Subfolder {
                    name,
                    path,
                    hidden: false,
                });
            }
            true
        },
    );
    folders.sort_by_cached_key(|folder| NaturalName::new(&folder.name));
    folders
}

/// What This PC has beside its drives: a phone, a camera, a network location.
fn devices() -> Result<Vec<Drive>, String> {
    let mut found = Vec::new();
    folder::walk(PLACE, tr(Text::ThisPc), |child| {
        if let (Some(root), Some(label)) = (child.path(), child.name())
            && drive_letter(&root).is_none()
        {
            let shortcuts = root
                .parent()
                .is_some_and(|parent| parent.ends_with("Network Shortcuts"));
            found.push(Drive {
                kind: child.type_name().unwrap_or_default().into(),
                filesystem: Default::default(),
                label: label.into(),
                capacity: None,
                category: match (shortcuts, root.is_absolute()) {
                    (true, _) => Category::Network,
                    (false, true) => Category::Folder,
                    (false, false) => Category::Device,
                },
                renames: child.rights().renames(),
                cells: child.item().map(|item| cells(&item)).unwrap_or_default(),
                root,
            });
        }
        true
    })?;
    Ok(found)
}

impl Drive {
    fn new(letter: u8) -> Self {
        Self {
            kind: Default::default(),
            filesystem: Default::default(),
            root: PathBuf::from(format!("{}:\\", char::from(letter))),
            // The label the last run read, so the first frame names the drive as Explorer does
            // instead of showing its letter until the volume answers.
            label: cached_label(letter)
                .unwrap_or_else(|| letter_label(letter))
                .into(),
            capacity: None,
            category: if mapped(letter) {
                Category::Network
            } else {
                Category::Device
            },
            renames: true,
            cells: Default::default(),
        }
    }

    fn is_drive(&self) -> bool {
        drive_letter(&self.root).is_some()
    }
}

impl grid::Row for Drive {
    /// Drives go by their letters, after what has none.
    fn rank(&self) -> (u8, NaturalName) {
        if self.is_drive() {
            (1, NaturalName::new(&self.root.to_string_lossy()))
        } else {
            (0, NaturalName::new(&self.label))
        }
    }
    fn cell(&self, field: usize) -> Option<&Cell> {
        self.cells.get(field)?.as_ref()
    }
}

impl grid::FilterRow for Drive {
    fn value_for_filter(
        &self,
        field: usize,
        _: Option<&crate::search::Date>,
    ) -> crate::listing::groups::Value {
        use crate::listing::groups::Value;
        match field {
            0 => Value::name(&self.label),
            TYPE => {
                let name = match self.category {
                    Category::Folder => Text::Folders,
                    Category::Device => Text::DevicesAndDrives,
                    Category::Network => Text::NetworkLocations,
                };
                Value::band(self.category as u8, tr(name))
            }
            TOTAL | FREE => self
                .capacity
                .map_or_else(Value::missing, |capacity| capacity.range(field == FREE)),
            _ => Value::text(grid::Row::cell(self, field).map_or("", |cell| &cell.text)),
        }
    }
}

impl Capacity {
    fn range(self, free: bool) -> crate::listing::groups::Value {
        use crate::listing::groups::Value;
        if free {
            if self.total == 0 {
                return Value::missing();
            }
            static LABELS: std::sync::LazyLock<[String; 10]> = std::sync::LazyLock::new(|| {
                std::array::from_fn(|band| {
                    let end = if band == 9 { 100 } else { band * 10 + 9 };
                    trf(Text::PercentFree, &[&(band * 10), &end])
                })
            });
            let band = (u128::from(self.available) * 10 / u128::from(self.total)).min(9) as usize;
            return Value::band(band as u8, &LABELS[band]);
        }
        const GIB: u64 = 1 << 30;
        const LIMITS: [u64; 6] = [0, 16 * GIB, 80 * GIB, 256 * GIB, 512 * GIB, 1024 * GIB];
        const LABELS: [&str; 7] = [
            "0 GB",
            "0 - 16 GB",
            "16 - 80 GB",
            "80 - 250 GB",
            "250 - 500 GB",
            "500 GB - 1 TB",
            "> 1 TB",
        ];
        let band = LIMITS.partition_point(|&limit| self.total > limit);
        Value::band(band as u8, LABELS[band])
    }
}

/// The cache file the drives' labels are kept in, beside the preferences.
const DRIVE_LABELS_FILE: &str = "drives.txt";

/// A drive's label changes only when the drive is renamed, so the labels read last run are kept
/// and the pane's drive rows are right on the first frame.
static DRIVE_LABELS: std::sync::OnceLock<std::sync::Mutex<crate::cache::Records>> =
    std::sync::OnceLock::new();

fn drive_labels() -> &'static std::sync::Mutex<crate::cache::Records> {
    DRIVE_LABELS
        .get_or_init(|| std::sync::Mutex::new(crate::cache::Records::load(DRIVE_LABELS_FILE)))
}

fn cached_label(letter: u8) -> Option<String> {
    let labels = drive_labels().lock().ok()?;
    labels.get(&char::from(letter).to_string()).cloned()
}

/// Keeps a label the volume just answered with, writing the file only when it is new.
fn remember_label(letter: u8, label: &str) {
    let Ok(mut labels) = drive_labels().lock() else {
        return;
    };
    if labels.insert(char::from(letter).to_string(), label.to_owned()) {
        labels.save(DRIVE_LABELS_FILE);
    }
}

fn drive_letter(root: &Path) -> Option<u8> {
    let mut components = root.components();
    let Component::Prefix(prefix) = components.next()? else {
        return None;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return None;
    };
    (components.next() == Some(Component::RootDir) && components.next().is_none())
        .then_some(letter.to_ascii_uppercase())
}

fn letter_label(letter: u8) -> String {
    format!("{}:", char::from(letter))
}

#[derive(Default)]
struct DriveDetails {
    kind: std::sync::Arc<str>,
    filesystem: SharedString,
    label: Option<String>,
    capacity: Option<Capacity>,
    category: Category,
    cells: Cells,
}

#[derive(Clone, Copy)]
struct Capacity {
    available: u64,
    total: u64,
}

// The projected binding is behind Win32_System_Diagnostics_Debug. Only this worker's mode changes.
#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetThreadErrorMode(mode: u32, previous: *mut u32) -> i32;
}

fn probe_drive(letter: u8) -> DriveDetails {
    const SEM_FAILCRITICALERRORS: u32 = 0x0001;
    // Suppress critical-error dialogs even for an empty removable drive or unavailable media.
    if unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, std::ptr::null_mut()) } == 0 {
        return DriveDetails::default();
    }
    let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    let path = PCWSTR(root.as_ptr());
    let (label, kind) = shell_details(path).unwrap_or_default();
    let mut volume = [0u16; 261];
    let mut system = [0u16; 261];
    let ready = unsafe {
        GetVolumeInformationW(path, Some(&mut volume), None, None, None, Some(&mut system))
    }
    .is_ok();
    let filesystem = if ready {
        display_text(&system).unwrap_or_default().into()
    } else {
        SharedString::default()
    };
    let label = label.or_else(|| {
        if ready {
            display_text(&volume).map(|text| format!("{text} ({})", letter_label(letter)))
        } else {
            None
        }
    });
    let mut available = 0;
    let mut total = 0;
    let capacity =
        unsafe { GetDiskFreeSpaceExW(path, Some(&mut available), Some(&mut total), None) }
            .ok()
            .map(|()| Capacity { available, total });
    let drive_type = unsafe { GetDriveTypeW(path) };
    let fallback = match drive_type {
        2 => tr(Text::UsbDrive),
        3 => tr(Text::LocalDisk),
        REMOTE => tr(Text::NetworkDrive),
        5 => tr(Text::CdDrive),
        6 => tr(Text::RamDisk),
        _ => tr(Text::LocalDisk),
    };
    DriveDetails {
        label,
        capacity,
        filesystem,
        kind: kind.as_deref().unwrap_or(fallback).into(),
        category: if drive_type == REMOTE {
            Category::Network
        } else {
            Category::Device
        },
        cells: read_cells(path).unwrap_or_default(),
    }
}

/// DRIVE_REMOTE
const REMOTE: u32 = 4;

/// Whether a letter stands for a folder on the network. This reads only what the letter is a
/// name for, so it answers at once even if the server does not.
fn mapped(letter: u8) -> bool {
    use windows::Win32::Storage::FileSystem::QueryDosDeviceW;
    let name = [u16::from(letter), u16::from(b':'), 0];
    let mut target = [0u16; 1024];
    let length = unsafe { QueryDosDeviceW(PCWSTR(name.as_ptr()), Some(&mut target)) };
    // Every provider writes "\Device\<provider>\;Z:<session>\server\share".
    length > 0 && display_text(&target).is_some_and(|target| target.contains("\\;"))
}

fn read_cells(path: PCWSTR) -> Option<Cells> {
    let _apartment = crate::shell::Apartment::ole().ok()?;
    let item: IShellItem2 = unsafe { SHCreateItemFromParsingName(path, None) }.ok()?;
    Some(cells(&item))
}

fn shell_details(path: PCWSTR) -> Option<(Option<String>, Option<String>)> {
    let _apartment = crate::shell::Apartment::initialize().ok()?;
    let mut info = SHFILEINFOW::default();
    let result = unsafe {
        SHGetFileInfoW(
            path,
            Default::default(),
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_DISPLAYNAME | SHGFI_TYPENAME,
        )
    };
    // Copy the member before borrowing it because the x86 ABI packs the struct.
    let name = info.szDisplayName;
    let kind = info.szTypeName;
    (result != 0).then(|| (display_text(&name), display_text(&kind)))
}

fn display_text(buffer: &[u16]) -> Option<String> {
    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..end]);
    (!text.trim().is_empty()).then_some(text)
}

const ALMOST_FULL: u64 = 10;

pub(crate) struct ThisPcPage {
    items: Items,
    volumes: Entity<Volumes>,
    _volumes_changed: Subscription,
    drives: Vec<Drive>,
}

impl ThisPcPage {
    pub(crate) fn new(rsexplorer: WeakEntity<RSExplorer>, cx: &mut Context<Self>) -> Self {
        let volumes = Volumes::shared(cx);
        let changed = cx.observe(&volumes, |page, _, cx| {
            page.sync(cx);
            cx.notify();
        });
        let mut page = Self {
            items: Items::new(rsexplorer, cx, USUAL.mode, Some(SortSpec::default())),
            volumes,
            _volumes_changed: changed,
            drives: Vec::new(),
        };
        page.items.unopened = true;
        page.items.selection.cursor = Some(0);
        page.open(cx);
        page
    }

    /// The drives are drawn as soon as it is known how the place was left. A phone can take
    /// seconds to answer, and comes after.
    fn open(&mut self, cx: &mut Context<Self>) {
        self.volumes.update(cx, Volumes::find_devices);
        let opening = shell_worker(|| {
            let _apartment = crate::shell::Apartment::ole()?;
            let place = Path::new(crate::places_tree::THIS_PC_PLACE);
            Ok(Opening::read(place, columns(), USUAL))
        });
        cx.spawn(async move |this, cx| {
            let opening = receive(opening).await;
            let _ = this.update(cx, |page, cx| {
                match opening {
                    Ok(opening) => page.items.open_as(opening),
                    Err(_) => page.items.unopened = false,
                }
                page.sync(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Volumes may disconnect or finish probing in any order. The selection belongs to
    /// their drive letters and must not silently jump to a different device.
    fn sync(&mut self, cx: &App) {
        let volumes = self.volumes.read(cx);
        let rows: Vec<_> = volumes
            .drives
            .values()
            .chain(&volumes.devices)
            .filter(|drive| grid::FilterRow::include(*drive, &self.items.grid.filters, None))
            .cloned()
            .collect();
        let (drives, groups) = match &self.items.arrangement {
            Some(now) => now.arrange(rows),
            None => (rows, Default::default()),
        };
        let same = |d: &Drive| (d.root.clone(), d.label.clone(), d.capacity.is_some());
        if self.items.grid.groups.groups != groups
            || !self.drives.iter().map(same).eq(drives.iter().map(same))
        {
            self.items.selection.remap(|i| {
                let path = &self.drives.get(i)?.root;
                drives.iter().position(|drive| drive.root == *path)
            });
            self.items.rows_changed();
        }
        self.drives = drives;
        self.items.grid.groups.replace(groups);
    }

    pub(crate) fn focus_handle(&self) -> FocusHandle {
        self.items.focus.clone()
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.volumes.update(cx, Volumes::refresh);
        self.open(cx);
    }

    pub(crate) fn counts(&self, _cx: &App) -> (usize, usize) {
        (self.drives.len(), self.items.selection.selected.len())
    }

    fn single(&self) -> Option<&Drive> {
        let selected = &self.items.selection.selected;
        self.drives
            .get(*selected.first()?)
            .filter(|_| selected.len() == 1)
    }

    /// The disk that is selected on its own. The tools for disks are not for the network.
    pub(crate) fn local_drive(&self) -> Option<&Path> {
        let drive = self.single()?;
        (drive.is_drive() && drive.category == Category::Device).then_some(&drive.root)
    }

    /// Something without a path is opened by the Shell.
    fn devices(&self) -> Option<shell::Objects> {
        let selected: Vec<_> = self
            .items
            .selection
            .selected
            .iter()
            .filter_map(|&index| self.drives.get(index))
            .collect();
        selected
            .iter()
            .any(|drive| !drive.root.is_absolute())
            .then(|| shell::Objects {
                root: PLACE,
                title: tr(Text::ThisPc),
                folders_only: false,
                paths: selected.iter().map(|drive| drive.root.clone()).collect(),
            })
    }
}

impl Collection for ThisPcPage {
    fn loading(&self, cx: &gpui::App) -> bool {
        self.volumes.read(cx).enumerating
    }
    fn settings(&self) -> crate::page::history::Settings {
        crate::page::history::Settings::Place
    }
    fn restore_settings(&mut self, _: crate::page::history::Settings, cx: &mut Context<Self>) {
        self.sync(cx);
    }
    fn items(&self) -> &Items {
        &self.items
    }
    fn items_mut(&mut self) -> &mut Items {
        &mut self.items
    }
    fn len(&self) -> usize {
        self.drives.len()
    }
    fn objects(&self) -> Option<shell::Objects> {
        self.devices()
    }
    fn context_menu(
        &mut self,
        at: gpui::Point<gpui::Pixels>,
        extended: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((path, label)) = self
            .single()
            .filter(|drive| crate::listing::on_device(&drive.root))
            .map(|device| (device.root.clone(), device.label.clone()))
        else {
            items::show_menu(self, at, extended, window);
            return;
        };
        let pane = self.items.pane.clone();
        window.defer(cx, move |window, cx| {
            let _ = pane.update(cx, |app, cx| {
                crate::context_menu::device_menu(app, path, label, at, extended, window, cx);
            });
        });
    }
    fn label_path(&self) -> Option<&Path> {
        self.single()
            .filter(|drive| drive.renames)
            .map(|drive| &*drive.root)
    }
    fn target(&self, index: usize) -> Option<Target<'_>> {
        let drive = self.drives.get(index)?;
        Some(if drive.is_drive() {
            Target::Drive(&drive.root)
        } else if drive.root.is_absolute() {
            Target::Directory(&drive.root)
        } else {
            Target::ShellItem
        })
    }
    fn label(&self, index: usize) -> &str {
        &self.drives[index].label
    }
    fn entry(&self, index: usize) -> Option<crate::listing::Entry> {
        let drive = self
            .drives
            .get(index)
            .filter(|drive| drive.root.is_absolute())?;
        Some(crate::listing::Entry::new(crate::listing::Record {
            path: drive.root.clone(),
            details: crate::listing::Details::Label(drive.label.as_str().into()),
            kind: drive.kind.clone(),
            suffix: Default::default(),
            is_dir: true,
            size: None,
            modified: None,
            sync: None,
        }))
    }
    fn supports(&self, command: &Command) -> bool {
        matches!(command, Command::SetFolderView(_)) || self.items.can_arrange(command)
    }
    fn apply(&mut self, command: &Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Command::SetFolderView(mode) = *command {
            let last = std::mem::replace(&mut self.items.mode, mode);
            self.items.grid.change_view(last, mode);
            self.items.reset_input();
            self.items.focus.focus(window, cx);
            cx.notify();
            return true;
        }
        if matches!(
            command,
            Command::OpenSelection | Command::NewWindowSelection
        ) && let Some(objects) = self.devices()
        {
            items::show_objects(&self.items, objects, shell::Action::Open, window, cx);
            return true;
        }
        grid::rearrange(self, command, window, cx)
    }
}

impl grid::Table for ThisPcPage {
    fn choices(&self, field: usize, cx: &App) -> grid::Choices {
        let drives = self
            .volumes
            .read(cx)
            .drives
            .values()
            .chain(&self.volumes.read(cx).devices)
            .cloned()
            .collect::<Vec<_>>();
        grid::choices(field, &self.items.grid, drives, |_| true)
    }
    fn refilter(&mut self, cx: &mut Context<Self>) {
        self.sync(cx);
    }
    fn arranged(&mut self, cx: &mut Context<Self>) {
        self.sync(cx);
    }
    fn property(&self, index: usize, field: usize) -> std::borrow::Cow<'_, str> {
        let drive = &self.drives[index];
        match field {
            0 => drive.label.as_str().into(),
            _ => grid::Row::cell(drive, field)
                .map_or("", |cell| &cell.text)
                .into(),
        }
    }
    fn icon(&self, index: usize, points: f32, scale: f32) -> IconKey {
        IconKey::destination(&self.drives[index].root, IconSize::new(points, scale))
    }
    fn kind(&self, index: usize) -> TileKind {
        if self.drives[index].capacity.is_some_and(|c| c.total > 0) {
            TileKind::Capacity
        } else {
            TileKind::Name
        }
    }
    fn info(&self, index: usize) -> grid::Info {
        let drive = &self.drives[index];
        let Some(capacity) = drive.capacity.filter(|c| c.total > 0) else {
            return grid::Info::default();
        };
        let detail = SharedString::from(trf(
            Text::FreeOf,
            &[
                &format_size(capacity.available),
                &format_size(capacity.total),
            ],
        ));
        let fraction =
            capacity.total.saturating_sub(capacity.available) as f64 / capacity.total as f64;
        let low = capacity.available.saturating_mul(ALMOST_FULL) < capacity.total;
        grid::Info {
            description: detail.clone(),
            fields: vec![
                ContentField::untitled(4, "", drive.filesystem.clone()),
                ContentField::untitled(5, "", detail),
            ],
            meter: Some(Meter {
                fraction: fraction as f32,
                low,
            }),
        }
    }
    fn tooltip(&self, index: usize) -> Option<String> {
        let capacity = self.drives[index].capacity?;
        let line = |label, bytes| trf(Text::LabelValue, &[&tr(label), &format_size(bytes)]);
        Some(format!(
            "{}\n{}",
            line(Text::SpaceFree, capacity.available),
            line(Text::TotalSize, capacity.total)
        ))
    }
    fn edit(&self, index: usize, cx: &App) -> Option<crate::inline_editor::Anchor> {
        let (path, anchor) = self.items.drive_editor(cx)?;
        (path == self.drives[index].root).then_some(anchor)
    }
}

impl Render for ThisPcPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let volumes = self.volumes.read(cx);
        let status = if volumes.enumeration_failed {
            Some((tr(Text::NoItems), theme.muted))
        } else if !volumes.enumerating && self.drives.is_empty() {
            Some((
                if self.items.grid.filters.empty() {
                    tr(Text::FolderIsEmpty)
                } else {
                    tr(grid::FILTER_EMPTY)
                },
                theme.muted,
            ))
        } else {
            None
        };
        div()
            .id("this-pc")
            .role(Role::Pane)
            .aria_label(tr(Text::ThisPc))
            .track_focus(&self.items.focus)
            .on_key_down(cx.listener(items::keyboard))
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(theme.surface))
            .text_color(rgb(theme.text))
            .text_size(px(12.))
            .children(status.map(|(message, color)| {
                div()
                    .id("this-pc-status")
                    .role(Role::Status)
                    .pl(px(14.))
                    .py(px(6.))
                    .text_color(rgb(color))
                    .child(message)
            }))
            .child(grid::render(self, None, window, cx))
    }
}
