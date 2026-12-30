mod adornment;
pub(crate) use adornment::Mounted;
mod associations;
pub(crate) use associations::Associations;
mod disk;
mod pictures;
mod pool;
mod program;
mod queue;
mod shortcut;
mod small;
mod thumbnails;
mod worker;

use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    hash::{Hash, Hasher},
    os::windows::ffi::OsStrExt,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use futures_channel::oneshot;
use gpui::{App, AppContext, Context, Entity, Global, RenderImage};
#[cfg(test)]
use image::Rgba;
use image::{Frame, RgbaImage, imageops};
use windows::{
    Win32::{
        Graphics::Imaging::{
            CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICBitmapSource,
            IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
            WICBitmapUseAlpha,
        },
        Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
        UI::{
            Controls::{IImageList, ILD_TRANSPARENT},
            Shell::{
                SHFILEINFOW, SHGFI_FLAGS, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_SMALLICON,
                SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW, SHGetImageList,
                SHIL_JUMBO,
            },
            WindowsAndMessaging::{DestroyIcon, HICON},
        },
    },
    core::{Interface, PCWSTR},
};

use crate::listing::Entry;

const BATCH_LIMIT: usize = 32;
const CLOUD_RETRY_MS: [u64; 6] = [500, 1000, 2000, 4000, 8000, 16000];
/// Bounds the shared raster cache so a long session cannot grow it without limit.
const CACHE_LIMIT: usize = 512;
const RASTER_BYTES: usize = 8 * 1024 * 1024;
// Match the first read and write to the same byte budget as the live
// viewport. An arbitrary half-cache limit leaves two of thirty visible
// previews behind at 200% even with space for every upcoming row.
const AHEAD_BYTES: usize = 3 * 1024 * 1024;
const VISIBLE_BYTES: usize = RASTER_BYTES - AHEAD_BYTES;
const MAX_PICTURE_EDGE: u32 = 512;

type Image = Arc<RenderImage>;

pub(crate) fn initial_scale() -> f32 {
    (unsafe { windows::Win32::UI::HiDpi::GetDpiForSystem() } as f32 / 96.).max(1.)
}

/// The Shell can supply different artwork for the same pixel dimensions.
/// Keep the logical frame choice in the cache key as well as the raster size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct IconSize {
    edge: u16,
    native_frame: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Small,
    Large,
    ExtraLarge,
    Jumbo,
}

impl IconSize {
    pub fn new(points: f32, scale: f32) -> Self {
        let pixels = ((points * scale).round() as u32).clamp(1, MAX_PICTURE_EDGE);
        // The 48-point Shell slot grows with DPI. A 96-pixel tile on a
        // 200% display can use its own drawing, while a 96-point Large
        // icon at 100% is filtered from the jumbo list.
        Self {
            edge: pixels as u16,
            native_frame: pixels <= 64 || points <= 48.,
        }
    }

    fn physical(pixels: u32) -> Self {
        Self::new(pixels as f32, 1.)
    }

    fn pixels(self) -> u32 {
        self.edge.into()
    }

    fn capacity(self, budget: usize) -> usize {
        budget / (4 * (self.pixels() as usize).pow(2))
    }

    pub(crate) fn ahead(self) -> usize {
        self.capacity(AHEAD_BYTES).min(48)
    }

    fn initial(self) -> usize {
        self.capacity(VISIBLE_BYTES).min(queue::AHEAD)
    }

    fn source(self) -> Source {
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXICON, SM_CXSMICON};
        if self.pixels() <= unsafe { GetSystemMetrics(SM_CXSMICON) }.max(1) as u32 {
            Source::Small
        } else if self.pixels() <= unsafe { GetSystemMetrics(SM_CXICON) }.max(1) as u32 {
            Source::Large
        } else if self.pixels() <= 48 {
            Source::ExtraLarge
        } else {
            Source::Jumbo
        }
    }

    fn frame(self) -> bool {
        self.native_frame || self.small()
    }

    fn small(self) -> bool {
        self.source() == Source::Small
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Artwork {
    Caption,
    Grid,
    Inline,
    Gallery,
    Badge,
    Fitted,
}

#[derive(Clone)]
pub(crate) struct IconKey {
    folder: bool,
    extension: OsString,
    place: Option<OsString>,
    size: IconSize,
    /// The file whose own picture the Shell should render, for the layouts that draw one.
    thumb: Option<OsString>,
    /// Gallery crops pictures itself. File icons include the Explorer frame.
    artwork: Artwork,
    modified: Option<std::time::SystemTime>,
}

impl PartialEq for IconKey {
    fn eq(&self, other: &Self) -> bool {
        self.raster() == other.raster()
    }
}
impl Eq for IconKey {}
impl Hash for IconKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.raster().hash(state);
    }
}

impl IconKey {
    // Pictures are decoded at a physical resolution. Keep the requested
    // Shell frame for the provisional type icon, but share the picture
    // across DPI changes. Folders and shortcuts can have their own frame.
    fn raster_size(&self) -> IconSize {
        if self.thumb.is_some() && self.place.is_none() {
            IconSize::physical(self.size.pixels())
        } else {
            self.size
        }
    }

    fn raster(&self) -> impl Eq + Hash + '_ {
        let Self {
            folder,
            extension,
            place,
            size: _,
            thumb,
            artwork,
            modified,
        } = self;
        (
            folder,
            extension,
            place,
            self.raster_size(),
            thumb,
            artwork,
            modified,
        )
    }

    /// Type artwork is real Shell data and contains no per-file content.
    /// Keep it independent from thumbnail height and picture identity.
    fn fallback(&self) -> Option<Self> {
        if self.thumb.is_none() || self.artwork == Artwork::Gallery {
            return None;
        }
        if self.folder {
            return Some(Self::folder(self.size));
        }
        if self.extension.is_empty() || self.place.is_some() {
            return None;
        }
        Some(Self::for_extension(&self.extension, self.size))
    }

    /// Use the same two Shell images Explorer shows until it knows a file's
    /// type or a folder's custom icon. Never assign a file icon to a badge,
    /// provider status, namespace, or Gallery image.
    fn stock(&self) -> Option<Self> {
        if matches!(self.artwork, Artwork::Badge | Artwork::Gallery) {
            return None;
        }
        if self.folder {
            return self.place.is_some().then(|| Self::folder(self.size));
        }
        (!self.extension.is_empty()).then(|| Self::document(self.size))
    }

    fn document(size: IconSize) -> Self {
        Self::for_extension(OsStr::new(""), size)
    }

    fn local_entry(entry: &Entry) -> bool {
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        let crate::listing::Details::Disk { flags, .. } = entry.details else {
            return false;
        };
        !entry.is_dir
            && entry.sync.is_none()
            && flags & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
            && !crate::shell::content::placeholder(flags)
    }

    pub(crate) fn ahead(entry: &Entry, points: f32, scale: f32, artwork: Artwork) -> Option<Self> {
        if !Self::local_entry(entry) {
            return None;
        }
        let key = Self::new(entry, points, scale).in_row(artwork);
        (key.thumb.is_some()
            && key.place.is_none()
            && crate::shell::content::picture_type(&key.extension))
        .then_some(key)
    }

    pub(crate) fn shortcut_badge(points: f32, scale: f32) -> Self {
        let size = IconSize::physical(shortcut::edge(points, scale));
        Self {
            artwork: Artwork::Badge,
            ..Self::folder(size)
        }
    }

    /// The Shell's own folder icon, for places that show a folder rather than a listed entry.
    pub(crate) fn folder(size: IconSize) -> Self {
        Self {
            folder: true,
            extension: OsString::new(),
            place: None,
            size,
            thumb: None,

            artwork: Artwork::Caption,
            modified: None,
        }
    }

    /// The icon the Shell draws for one item by its parsing name: a known folder, a drive or
    /// a shell namespace such as "shell:Home", which a file-attribute lookup cannot reach.
    pub(crate) fn place(name: &str, size: IconSize) -> Self {
        Self {
            folder: false,
            extension: OsString::new(),
            place: Some(OsString::from(name)),
            size,
            thumb: None,

            artwork: Artwork::Caption,
            modified: None,
        }
    }

    /// Use the known-folder identity even if a synced pin has lost its desktop.ini.
    /// Match by redirected path, so an unrelated folder named "Music" stays ordinary.
    pub(crate) fn pin(path: &std::path::Path, _label: &str, size: IconSize) -> Self {
        use windows::Win32::UI::Shell::{
            FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music,
            FOLDERID_Pictures, FOLDERID_Videos,
        };
        static KNOWN: std::sync::OnceLock<Vec<(std::path::PathBuf, String)>> =
            std::sync::OnceLock::new();
        let known = KNOWN.get_or_init(|| {
            [
                FOLDERID_Desktop,
                FOLDERID_Downloads,
                FOLDERID_Documents,
                FOLDERID_Music,
                FOLDERID_Pictures,
                FOLDERID_Videos,
            ]
            .into_iter()
            .filter_map(|id| {
                let path = crate::listing::known_folder(&id)?;
                Some((path, known_folder(&format!("{id:?}"))))
            })
            .collect()
        });
        if let Some((_, name)) = known.iter().find(|(folder, _)| folder == path) {
            Self::place(name, size)
        } else {
            Self::destination(path, size)
        }
    }

    /// Windows' SIID_SERVERSHARE artwork, without probing a sleeping distribution.
    pub(crate) fn server_share(size: IconSize) -> Self {
        Self::resource(r"%SystemRoot%\System32\imageres.dll,-143", size)
    }

    /// Tabs, the navigation tree and address history share the same Shell identities.
    pub(crate) fn destination(path: &std::path::Path, size: IconSize) -> Self {
        if crate::listing::paths::wsl_root(path).is_some() {
            return Self::server_share(size);
        }
        match crate::listing::shell_namespace(path) {
            Some(name) => Self::place(name, size),
            None => Self {
                place: Some(path.as_os_str().to_owned()),
                ..Self::folder(size)
            },
        }
    }
    fn recycle_bin(&self) -> bool {
        self.place.as_deref().is_some_and(|name| {
            crate::listing::shell_namespace(std::path::Path::new(crate::listing::RECYCLE_PLACE))
                .is_some_and(|recycle| name == OsStr::new(recycle))
        })
    }

    /// Run only on a worker. Network and removable pins remain ordinary
    /// visible Shell requests and never delay the first Home frame.
    fn local_pin(&self) -> bool {
        self.thumb.is_none()
            && self.place.as_deref().is_some_and(|name| {
                name.as_encoded_bytes().starts_with(KNOWN_FOLDER.as_bytes())
                    || self.recycle_bin()
                    || crate::shell::content::fixed_drive(std::path::Path::new(name))
            })
    }

    /// Explorer uses this system image for the trailing Quick access marker.
    pub(crate) fn pinned(size: IconSize) -> Self {
        Self::resource(r"%SystemRoot%\System32\imageres.dll,-5100", size)
    }

    /// The two status-bar buttons have their own light, dark, white-on-black
    /// and black-on-white artwork. The command bar uses a different family.
    pub(crate) fn view_switches(size: IconSize, dark: bool, contrast: bool) -> [Self; 2] {
        let variant = match (contrast, dark) {
            (false, false) => 0,
            (false, true) => 1,
            (true, true) => 2,
            (true, false) => 3,
        };
        [51680, 51684].map(|base| {
            Self::resource(
                &format!(r"%SystemRoot%\System32\shell32.dll,-{}", base + variant),
                size,
            )
        })
    }

    /// The picture the Shell renders for a file at this size, for a place that draws the image
    /// itself rather than its type's icon, as Explorer's Gallery does.
    pub(crate) fn picture(
        path: &OsStr,
        points: f32,
        scale: f32,
        modified: Option<std::time::SystemTime>,
    ) -> Self {
        Self {
            folder: false,
            extension: OsString::new(),
            place: None,
            size: IconSize::new(points, scale),
            thumb: Some(path.to_os_string()),

            artwork: Artwork::Gallery,
            modified,
        }
    }

    /// An icon resource the registry names directly, such as "shell32.dll,-16769": the file and
    /// the icon within it, which a New menu row can declare in place of its type's icon.
    fn is_resource(&self) -> bool {
        self.place
            .as_deref()
            .is_some_and(|name| name.as_encoded_bytes().starts_with(RESOURCE.as_bytes()))
    }

    pub(crate) fn resource(resource: &str, size: IconSize) -> Self {
        Self::place(&format!("{RESOURCE}{resource}"), size)
    }

    /// The Shell's icon for a file type, by its extension without the dot, for a place that
    /// shows a type rather than a listed item.
    pub(crate) fn for_extension(extension: &OsStr, size: IconSize) -> Self {
        Self {
            folder: false,
            extension: extension.to_ascii_lowercase(),
            place: None,
            size,
            thumb: None,

            artwork: Artwork::Caption,
            modified: None,
        }
    }

    pub(crate) fn in_row(mut self, artwork: Artwork) -> Self {
        if self.thumb.is_some() && !self.folder && self.artwork != Artwork::Gallery {
            self.artwork = artwork;
        }
        self
    }

    /// The icon or picture for one listed item drawn `points` wide at `scale` device pixels per
    /// point.
    pub(crate) fn new(entry: &Entry, points: f32, scale: f32) -> Self {
        if entry.rights().is_some() {
            return Self::pin(&entry.path, "", IconSize::new(points, scale));
        }
        Self::for_path(&entry.path, entry.is_dir, entry.modified, points, scale)
    }

    pub(crate) fn for_path(
        path: &std::path::Path,
        folder: bool,
        modified: Option<std::time::SystemTime>,
        points: f32,
        scale: f32,
    ) -> Self {
        let extension = if folder {
            OsString::new()
        } else {
            let extension = crate::listing::extension(path);
            if extension.encode_wide().take(33).count() > 32 {
                OsString::new()
            } else {
                extension.to_ascii_lowercase()
            }
        };
        // Explorer draws an item's own picture in the layouts whose cells are big enough for
        // one: an image file's contents, or the preview a folder composes for itself. Every
        // other layout, and every item the Shell has no picture for, keeps the type icon.
        static ICONS_ONLY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let thumb = (points >= 32.
            && !*ICONS_ONLY.get_or_init(|| crate::listing::explorer_flag("IconsOnly"))
            && (folder
                || crate::shell::content::picture_type(&extension)
                || crate::shell::content::video_type(&extension)
                || matches!(extension.to_str(), Some("lnk" | "pdf" | "svg"))))
        .then(|| path.as_os_str().to_os_string());
        // A folder is asked about by its own path, so the Shell answers with the same bitmap
        // Explorer paints - a type lookup by attributes only ever reaches a generic folder.
        let specific = folder
            || matches!(
                extension.to_str(),
                Some("exe" | "ico" | "lnk" | "url" | "cpl" | "msc")
            )
            || associations::per_item(&extension);
        let place = specific.then(|| path.as_os_str().to_os_string());
        let modified = (specific || thumb.is_some()).then_some(modified).flatten();
        Self {
            folder,
            extension,
            place,
            size: IconSize::new(points, scale),

            thumb,
            artwork: Artwork::Caption,
            modified,
        }
    }
}

struct SharedIcons(Entity<ShellIcons>);
impl Global for SharedIcons {}

/// What a frame knows about one key's bitmap, which decides what a row draws with it.
#[derive(Clone)]
pub(crate) enum IconState {
    /// The Shell's bitmap is here, ready to draw.
    Ready(Image),
    /// Real file-class artwork while a file-specific thumbnail is pending.
    Type(Image),
    /// The Shell has no bitmap for this key, so the layout draws the outline it falls back to.
    Absent,
    /// Pending artwork may use a cached type icon while the actual image is decoded.
    Pending,
}

impl IconState {
    /// Never read a file or scan a raster to measure the grid.
    pub(crate) fn slot_height(&self) -> Option<u16> {
        match self {
            Self::Ready(image) => Some(image.size(0).height.0 as u16),
            Self::Pending | Self::Absent | Self::Type(_) => None,
        }
    }

    /// A real Shell image for the item, including type artwork while its preview loads.
    pub(crate) fn ready(self) -> Option<Image> {
        match self {
            Self::Ready(image) | Self::Type(image) => Some(image),
            Self::Absent | Self::Pending => None,
        }
    }
}

/// The listing gets a snapshot of relevant keys and the current window
/// group's decoders. Neither retains any GPUI views or displayed images.
#[derive(Default)]
pub(crate) struct Listing {
    pub keys: HashSet<IconKey>,
    decoders: pictures::Decoders,
}

impl Listing {
    pub(crate) fn resources(&self, size: IconSize) -> impl Iterator<Item = IconKey> {
        self.keys
            .iter()
            .filter(move |key| key.size == size && key.is_resource())
            .cloned()
    }
}

/// Completed small icons or reusable type artwork handed to the UI with a listing.
#[derive(Default)]
pub(crate) struct FirstIcons {
    opener: Option<String>,
    previews: Option<Box<pictures::Pictures>>,
    current: Vec<(IconKey, Image)>,
    // A shortcut's target or the default app for a file type can change
    // independently of file timestamps. Show the last frame until checked.
    restored: Vec<(IconKey, Image)>,
}

impl FirstIcons {
    /// Decode each missing system resource once on the property worker.
    pub(crate) fn resources(
        names: impl Iterator<Item = &'static str>,
        size: IconSize,
        cached: HashSet<IconKey>,
    ) -> Self {
        let keys = names
            .collect::<HashSet<_>>()
            .into_iter()
            .map(|name| IconKey::resource(name, size))
            .filter(|key| !cached.contains(key))
            .collect();
        Self::system(keys)
    }

    fn system(keys: Vec<IconKey>) -> Self {
        let mut first = Self::default();
        if !keys.is_empty()
            && let Some(mut session) = worker::Session::new()
        {
            let loaded = load_batch(&keys, &pool::Pool::default(), false, &mut session);
            first.current = keys
                .into_iter()
                .zip(loaded)
                .filter_map(|(key, (image, _))| image.map(|image| (key, image)))
                .collect();
        }
        first
    }

    /// A fast tile batch should reach the same frame as the names. Return
    /// immediately on completion and keep missed requests alive for scrolling.
    pub(crate) async fn collect_ready(&mut self, executor: &gpui::BackgroundExecutor) {
        if let Some(batch) = self.previews.as_mut() {
            batch
                .collect(&mut self.current, executor.timer(Duration::from_millis(24)))
                .await;
        }
    }

    /// Start the small navigation images while the renderer is starting.
    /// The window never waits for this batch. Unknown, remote and removable
    /// destinations stay on the normal visible-item path.
    pub(crate) fn navigation(
        places: Arc<Vec<crate::listing::Location>>,
    ) -> oneshot::Receiver<Self> {
        use crate::listing::{self, Section};
        use std::path::Path;

        let (send, receive) = oneshot::channel();
        let _ = thread::Builder::new()
            .name("rsexplorer-initial-icons".into())
            .spawn(move || {
                let size = IconSize::new(crate::tree_view::row::ICON, initial_scale());
                let opener = crate::native_actions::folder_application();
                let mut keys = vec![
                    IconKey::pinned(size),
                    IconKey::folder(size),
                    IconKey::document(size),
                    IconKey::resource(&opener, size),
                ];
                for place in [crate::places_tree::THIS_PC_PLACE, listing::NETWORK_PLACE] {
                    keys.push(IconKey::destination(Path::new(place), size));
                }
                if listing::linux_available() {
                    keys.push(IconKey::destination(Path::new(listing::LINUX_PLACE), size));
                }
                for entry in places.iter() {
                    if keys.len() == BATCH_LIMIT || send.is_canceled() {
                        break;
                    }
                    if !crate::shell::content::fixed_drive(&entry.path)
                        && listing::shell_namespace(&entry.path).is_none()
                    {
                        continue;
                    }
                    let key = match entry.section {
                        Section::QuickAccess { .. } => {
                            IconKey::pin(&entry.path, &entry.label, size)
                        }
                        _ => IconKey::destination(&entry.path, size),
                    };
                    if !keys.contains(&key) {
                        keys.push(key);
                    }
                }
                if !send.is_canceled() {
                    let mut first = Self::system(keys);
                    first.opener = Some(opener);
                    let _ = send.send(first);
                }
            });
        receive
    }

    /// The first frame needs at most two stock images. Fetch those first,
    /// then use the remainder of the budget for common file associations.
    /// Neither step parses an item path, contacts a provider or extracts
    /// thumbnails. Work on the items themselves belongs to the viewport.
    fn classes(
        entries: &[Entry],
        points: f32,
        scale: f32,
        mut known: HashSet<IconKey>,
    ) -> Vec<IconKey> {
        let size = IconSize::new(points, scale);
        let mut stock = Vec::with_capacity(2);
        let mut types = Vec::new();
        for entry in entries.iter().take(queue::AHEAD) {
            if entry.is_place() {
                continue;
            }
            let key = if entry.is_dir {
                IconKey::folder(size)
            } else {
                IconKey::document(size)
            };
            if known.insert(key.clone()) {
                stock.push(key);
            }
            if !entry.is_dir && types.len() < BATCH_LIMIT {
                let key = IconKey::new(entry, points, scale);
                if key.place.is_none() {
                    let kind = key.fallback().unwrap_or(key);
                    if known.insert(kind.clone()) {
                        types.push(kind);
                    }
                }
            }
        }
        // A grid containing a single kind of picture has one real fallback.
        // Prefer it to a plain document before any thumbnail is ready.
        if points >= 32.
            && types.len() == 1
            && crate::shell::content::picture_type(&types[0].extension)
            && entries.iter().take(queue::AHEAD).all(|entry| {
                !entry.is_dir
                    && entry
                        .path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case(&types[0].extension))
            })
        {
            return types;
        }
        stock.extend(types);
        stock
    }

    /// Only read our local cache. The directory enumeration already supplied
    /// file revisions, so this does not open the originals, even on a miss.
    /// An expansion or a miss must not hold up a folder change.
    fn saved(
        entries: &[Entry],
        points: f32,
        scale: f32,
        known: &Listing,
        deadline: Instant,
        cancel: &AtomicBool,
        pool: &pool::Pool,
    ) -> Self {
        let size = IconSize::new(points, scale);
        let count = size.initial();
        let mut first = Self::default();
        let mut frames = disk::frames::Reader::default();
        let mut missing = Vec::new();
        for entry in entries.iter().take(count) {
            if cancel.load(Ordering::Relaxed) || (!frames.loaded() && Instant::now() >= deadline) {
                break;
            }
            let key = if points < 32. {
                if !IconKey::local_entry(entry)
                    || !entry.path.extension().is_some_and(|ext| {
                        ["lnk", "exe", "ico"]
                            .iter()
                            .any(|kind| ext.eq_ignore_ascii_case(kind))
                    })
                {
                    continue;
                }
                IconKey::new(entry, points, scale)
            } else if let Some(key) = IconKey::ahead(entry, points, scale, Artwork::Grid) {
                key
            } else {
                continue;
            };
            if known.keys.contains(&key) {
                continue;
            }
            let pixels = if points < 32. {
                entry
                    .modified
                    .zip(entry.size)
                    .and_then(|(time, bytes)| disk::frames::FrameKey::new(&key, time, bytes))
                    .and_then(|item| frames.get(item))
            } else {
                disk::File::for_picture(&key, entry).and_then(|file| file.read())
            };
            if let Some(pixels) = pixels
                && pixels.width() <= size.pixels()
                && pixels.height() <= size.pixels()
            {
                let row = (key, pool.intern(pixels, |_| {}));
                if points < 32. {
                    first.restored.push(row);
                } else {
                    first.current.push(row);
                }
            } else if points >= 32. {
                missing.push(key);
            }
        }
        if !cancel.load(Ordering::Relaxed) {
            first.previews = known.decoders.start(missing).map(Box::new);
        }
        first
    }

    pub(crate) fn load(
        entries: &[Entry],
        local: bool,
        points: f32,
        scale: f32,
        known: Listing,
        mut types: Associations,
        cancel: &AtomicBool,
    ) -> Self {
        const BUDGET: Duration = Duration::from_millis(12);
        if entries.is_empty() || cancel.load(Ordering::Relaxed) {
            return Self::default();
        }
        let deadline = Instant::now() + BUDGET;
        let pool = &known.decoders.pool;
        pool.trim();
        let mut first = if local {
            Self::saved(entries, points, scale, &known, deadline, cancel, pool)
        } else {
            Self::default()
        };
        let badge = first
            .restored
            .iter()
            .any(|(key, _)| key.extension.eq_ignore_ascii_case("lnk"))
            .then(|| IconKey::shortcut_badge(points, scale))
            .filter(|key| !known.keys.contains(key));
        let mut keys = Self::classes(entries, points, scale, known.keys);
        // Read the local type table once before any potentially slow
        // Shell lookup. One miss must not hide later in-memory hits.
        types.frames.for_size(IconSize::new(points, scale));
        keys.retain(|key| {
            if cancel.load(Ordering::Relaxed)
                || (!types.frames.loaded() && Instant::now() >= deadline)
            {
                return true;
            }
            if let Some(icon) =
                disk::frames::FrameKey::association(key).and_then(|frame| types.frames.get(frame))
            {
                first
                    .restored
                    .push((key.clone(), pool.intern(icon, |_| {})));
                false
            } else {
                true
            }
        });
        if let Some(badge) = badge {
            keys.insert(0, badge);
        }
        if keys.is_empty() || cancel.load(Ordering::Relaxed) {
            return first;
        }
        let Ok(_apartment) = crate::shell::Apartment::initialize() else {
            return first;
        };
        let Some(factory) = imaging_factory() else {
            return first;
        };
        let mut batch = pool::Batch::default();
        let mut pending = disk::Batch::default();
        types.finish(&mut keys, &mut first, &mut pending, deadline, cancel);
        let single = points >= 32.
            && keys.len() == 1
            && crate::shell::content::picture_type(&keys[0].extension);
        for key in keys {
            let stock = single || key.extension.is_empty();
            if cancel.load(Ordering::Relaxed) || (!stock && Instant::now() >= deadline) {
                break;
            }
            if key.artwork == Artwork::Badge {
                if let Some(icon) = shortcut::badge(key.size.pixels(), &factory) {
                    first.current.push((key, pool.intern(icon, |_| {})));
                }
                continue;
            }
            if let Some(image) = batch
                .lookup(&key, &factory, pool)
                .or_else(|| load_type(&key, &factory).map(|image| pool.intern(image, |_| {})))
            {
                if let Some(frame) = disk::frames::FrameKey::association(&key) {
                    pending.save_frame(frame, &image);
                }
                first.current.push((key, image));
            }
        }
        pending.submit();
        first
    }
}

struct Raster {
    image: Option<Image>,
    used: u64,
    // A prediction is less important than anything actually on screen,
    // but more important than old rows we just scrolled past.
    expected: u64,
    retries: u8,
    retry_at: Option<Instant>,
}

#[derive(Default)]
pub(crate) struct ShellIcons {
    startup: Option<oneshot::Receiver<FirstIcons>>,
    opener: Option<String>,
    images: HashMap<IconKey, Raster>,
    pages: Vec<pictures::Page>,
    first_write: Option<Arc<disk::AfterFrame>>,
    worker: worker::Worker,
    decoders: pictures::Decoders,
    queue: queue::Queue<gpui::AnyWindowHandle>,
    owners: HashMap<gpui::ImageId, usize>,
    loading: bool,
    bytes: usize,
    epoch: u64,
    painting: bool,
}

impl ShellIcons {
    pub(crate) fn prepare(artwork: oneshot::Receiver<FirstIcons>, cx: &mut App) {
        Self::shared(cx).update(cx, |icons, _| icons.startup = Some(artwork));
    }

    fn shared(cx: &mut App) -> Entity<Self> {
        if let Some(icons) = cx.try_global::<SharedIcons>() {
            return icons.0.clone();
        }
        let icons = cx.new(|_| Self::default());
        crate::window_cache::set(cx, SharedIcons(icons.clone()));
        icons
    }

    /// Set before the first menu opens. Subsequent Shell queries can
    /// replace the association if Settings or another program changed it.
    pub(crate) fn folder_application(size: IconSize, cx: &App) -> Option<IconKey> {
        let icons = cx.try_global::<SharedIcons>()?.0.read(cx);
        Some(IconKey::resource(icons.opener.as_deref()?, size))
    }

    pub(crate) fn set_folder_application(resource: String, cx: &mut App) {
        Self::shared(cx).update(cx, |icons, _| icons.opener = Some(resource));
    }

    pub(crate) fn cached_resources(size: IconSize, cx: &App) -> HashSet<IconKey> {
        let Some(icons) = cx.try_global::<SharedIcons>() else {
            return HashSet::new();
        };
        icons
            .0
            .read(cx)
            .images
            .iter()
            .filter(|(key, cached)| key.size == size && cached.image.is_some() && key.is_resource())
            .map(|(key, _)| key.clone())
            .collect()
    }

    pub(crate) fn known_for_listing(path: &std::path::Path, cx: &App) -> Listing {
        let Some(icons) = cx.try_global::<SharedIcons>() else {
            return Listing::default();
        };
        let icons = icons.0.read(cx);
        let keys = icons
            .images
            .keys()
            .chain(icons.pages.iter().flat_map(pictures::Page::keys))
            .filter(|key| {
                if key.is_resource() {
                    return icons
                        .images
                        .get(*key)
                        .is_some_and(|entry| entry.image.is_some());
                }
                if let Some(file) = program::small_file(key) {
                    return file.parent() == Some(path);
                }
                key.place.is_none()
                    && match key.thumb.as_deref() {
                        None => matches!(key.artwork, Artwork::Caption | Artwork::Badge),
                        Some(name) => {
                            key.artwork == Artwork::Grid
                                && std::path::Path::new(name).parent() == Some(path)
                        }
                    }
            })
            .cloned()
            .collect();
        Listing {
            keys,
            decoders: icons.decoders.clone(),
        }
    }

    /// Only the first window of items can have been prepared with a new
    /// listing. Later rows are measured as the viewport reaches them.
    pub(crate) fn cached_heights(
        count: usize,
        key: impl Fn(usize) -> IconKey,
        cx: &App,
    ) -> Vec<(usize, u16)> {
        let Some(shared) = cx.try_global::<SharedIcons>() else {
            return Vec::new();
        };
        let cache = shared.0.read(cx);
        (0..count.min(queue::AHEAD))
            .filter_map(|index| {
                let image = cache.images.get(&key(index))?.image.as_ref()?;
                let size = image.size(0);
                (size.height < size.width).then_some((index, size.height.0 as u16))
            })
            .collect()
    }

    pub(crate) fn install_first(mut first: FirstIcons, cx: &mut App) {
        let writes = first.previews.as_mut().and_then(|page| page.writes.take());
        let pending = first
            .previews
            .take()
            .filter(|batch| !batch.take_complete(&mut first.current));
        if pending.is_none() && first.current.is_empty() && first.restored.is_empty() {
            return;
        }
        Self::shared(cx).update(cx, |icons, cx| {
            if let Some(writes) = writes
                && let Some(older) = icons.first_write.replace(writes)
            {
                older.flush();
            }
            icons.merge(first, cx);
            if let Some(batch) = pending {
                batch.install(icons, cx);
            }
        });
    }

    fn merge(&mut self, first: FirstIcons, cx: &mut App) {
        if self.opener.is_none() {
            self.opener = first.opener;
        }
        for (images, recheck) in [(first.current, false), (first.restored, true)] {
            for (key, image) in images {
                if self.images.contains_key(&key) {
                    continue;
                }
                if recheck {
                    self.insert(key.clone(), Some(image));
                    self.images.get_mut(&key).unwrap().retry_at = Some(Instant::now());
                } else {
                    self.insert(key, Some(image));
                }
            }
        }
        for image in self.evict() {
            cx.drop_image(image, None);
        }
    }

    /// Small navigation icons can use different artwork from a tile, even
    /// for the same folder. Ask the normal decoders for the exact size.
    pub(crate) fn prepare_pins(
        keys: impl Iterator<Item = IconKey>,
        size: IconSize,
        cx: &mut App,
    ) -> FirstIcons {
        let entity = Self::shared(cx);
        let icons = entity.read(cx);
        let pending = keys
            .take(size.initial().min(BATCH_LIMIT))
            .filter(|key| !icons.images.contains_key(key) && !icons.preparing(key))
            .collect();
        FirstIcons {
            previews: icons.decoders.start(pending).map(Box::new),
            ..Default::default()
        }
    }

    /// Supplementary icons, e.g. a menu opening over a scrolling file view.
    pub(crate) fn visible(
        keys: &[IconKey],
        owner: gpui::AnyWindowHandle,
        cx: &mut App,
    ) -> Vec<IconState> {
        if keys.is_empty() {
            return Vec::new();
        }
        Self::shared(cx).update(cx, |icons, cx| {
            icons.request(keys, owner, false, Vec::new(), cx)
        })
    }
    /// The current viewport replaces all outstanding file requests in this window.
    pub(crate) fn items(keys: &[IconKey], window: &gpui::Window, cx: &mut App) -> Vec<IconState> {
        Self::grid(keys, Vec::new(), window, cx)
    }
    pub(crate) fn grid(
        keys: &[IconKey],
        ahead: Vec<IconKey>,
        window: &gpui::Window,
        cx: &mut App,
    ) -> Vec<IconState> {
        Self::shared(cx).update(cx, |icons, cx| {
            let owner = window.window_handle();
            let Some(writes) = icons.first_write.take() else {
                return icons.request(keys, owner, true, ahead, cx);
            };
            // Keep predicted rows in the raster budget now, but don't
            // start reading them or writing the cache during this draw.
            let states = icons.request(keys, owner, true, Vec::new(), cx);
            let epoch = icons.epoch;
            icons.anticipate(&ahead);
            let weak = cx.weak_entity();
            window.on_next_frame(move |_, cx| {
                writes.flush();
                if !ahead.is_empty() {
                    let _ = weak.update(cx, |icons, cx| {
                        // A newer draw may already have replaced these predictions.
                        if epoch != icons.epoch {
                            return;
                        }
                        icons.queue.anticipate(owner, ahead);
                        if !icons.loading {
                            icons.pump(None, cx);
                        }
                    });
                }
            });
            states
        })
    }
    // Only an actual render advances the visible set. Finishing a batch
    // does not tell us that the viewport moved, and the first scroll can
    // already be completely cached.
    fn begin_paint(&mut self) -> bool {
        if self.painting {
            return false;
        }
        self.painting = true;
        self.epoch = self.epoch.wrapping_add(1);
        true
    }

    fn anticipate(&mut self, ahead: &[IconKey]) {
        for key in ahead {
            if let Some(raster) = self.images.get_mut(key) {
                raster.expected = self.epoch;
            }
        }
    }

    fn insert_ahead(&mut self, key: IconKey, image: Image) {
        // The viewport might have loaded this key while it was queued.
        if !self.images.contains_key(&key) {
            self.insert(key.clone(), Some(image));
            let raster = self.images.get_mut(&key).unwrap();
            raster.used = 0;
            raster.expected = self.epoch;
        }
    }

    fn request(
        &mut self,
        keys: &[IconKey],
        owner: gpui::AnyWindowHandle,
        files: bool,
        ahead: Vec<IconKey>,
        cx: &mut Context<Self>,
    ) -> Vec<IconState> {
        // Poll after the renderer creates its window. A slow provider must
        // never make opening that window wait for a navigation icon.
        if let Some(mut ready) = self.startup.take() {
            match ready.try_recv() {
                Ok(Some(icons)) => self.merge(icons, cx),
                Ok(None) => self.startup = Some(ready),
                Err(_) => {}
            }
        }
        if self.begin_paint() {
            // Title, navigation, list and menu can request icons during
            // the same draw. Keep their visible entries together.
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |icons, _| icons.painting = false);
            });
        }
        if !self.pages.is_empty() {
            self.before_draw(keys, owner, files, cx);
        }
        let mut missing = Vec::new();
        let mut seen = HashSet::new();
        let now = Instant::now();
        let mut fallbacks = Vec::new();
        let states = keys
            .iter()
            .map(|key| {
                let present = self.images.get_mut(key);
                let complete = present.is_some();
                if present
                    .as_ref()
                    .is_none_or(|r| r.retry_at.is_some_and(|when| when <= now))
                    && missing.len() < queue::AHEAD
                    && seen.insert(key)
                    && !self.pages.iter().any(|page| page.contains(key))
                {
                    missing.push(key.clone());
                }
                if let Some(raster) = present {
                    raster.used = self.epoch;
                    if let Some(image) = &raster.image {
                        return IconState::Ready(image.clone());
                    }
                }
                let classes = key
                    .fallback()
                    .into_iter()
                    .chain(files.then(|| key.stock()).flatten());
                for class in classes {
                    if let Some(raster) = self.images.get_mut(&class) {
                        raster.used = self.epoch;
                        if raster.retry_at.is_some_and(|when| when <= now)
                            && fallbacks.len() < 8
                            && !fallbacks.contains(&class)
                        {
                            fallbacks.push(class);
                        }
                        if let Some(image) = &raster.image {
                            return IconState::Type(image.clone());
                        }
                    } else if fallbacks.len() < 8 && !fallbacks.contains(&class) {
                        fallbacks.push(class);
                    }
                }
                if complete {
                    IconState::Absent
                } else {
                    IconState::Pending
                }
            })
            .collect();
        if files {
            self.anticipate(&ahead);
            self.queue.anticipate(owner, ahead);
        }
        self.queue.request(owner, files, missing);
        if !fallbacks.is_empty() {
            self.queue.request(owner, false, fallbacks);
        }
        if !self.loading {
            self.pump(None, cx);
        }
        states
    }

    fn pump(&mut self, finished: Option<gpui::AnyWindowHandle>, cx: &mut Context<Self>) {
        let mut wake = Vec::new();
        if let Some(owner) = finished {
            wake.push(owner);
        }
        if let Some((owner, keys)) = self.queue.next(
            |key| {
                self.images
                    .get(key)
                    .is_some_and(|raster| raster.retry_at.is_none_or(|when| when > Instant::now()))
            },
            |owner| {
                if !wake.contains(&owner) {
                    wake.push(owner);
                }
            },
        ) {
            self.load(owner, keys, false, cx);
        } else if let Some((owner, keys)) = self.queue.next_ahead(|key| {
            self.images.contains_key(key) || self.pages.iter().any(|page| page.contains(key))
        }) {
            self.load(owner, keys, true, cx);
        }
        Self::refresh(wake, cx);
    }

    fn refresh(wake: Vec<gpui::AnyWindowHandle>, cx: &mut Context<Self>) {
        if wake.is_empty() {
            return;
        }
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            for owner in wake {
                if owner.update(cx, |_, window, _| window.refresh()).is_err() {
                    let _ = weak.update(cx, |icons, _| icons.queue.cancel(owner));
                }
            }
        });
    }

    fn insert(&mut self, key: IconKey, image: Option<Image>) -> Option<Image> {
        if let Some(icon) = &image {
            // A cache confirmation must not replace a live atlas tile or
            // break sharing with other types that use the same pixels.
            if let Some(existing) = self.images.get_mut(&key)
                && let Some(previous) = &existing.image
                && previous.size(0) == icon.size(0)
                && previous.as_bytes(0) == icon.as_bytes(0)
            {
                existing.used = self.epoch;
                existing.retry_at = None;
                existing.retries = 0;
                return None;
            }
            let owners = self.owners.entry(icon.id).or_default();
            if *owners == 0 {
                self.bytes += icon.as_bytes(0).map_or(0, <[u8]>::len);
            }
            *owners += 1;
        }
        let previous = self.images.insert(
            key,
            Raster {
                image,
                used: self.epoch,
                expected: 0,
                retries: 0,
                retry_at: None,
            },
        );
        previous.and_then(|r| self.release(r))
    }

    fn release(&mut self, raster: Raster) -> Option<Image> {
        let image = raster.image?;
        let owners = self.owners.get_mut(&image.id)?;
        *owners -= 1;
        if *owners != 0 {
            return None;
        }
        self.owners.remove(&image.id);
        self.bytes -= image.as_bytes(0).map_or(0, <[u8]>::len);
        Some(image)
    }

    /// Protect the current visible set even on a very large display. An entry count
    /// alone is a poor budget: a 256px picture takes as much space as 256 small icons.
    fn evict(&mut self) -> Vec<Image> {
        if self.images.len() <= CACHE_LIMIT && self.bytes <= RASTER_BYTES {
            return Vec::new();
        }
        let mut old: Vec<_> = self
            .images
            .iter()
            .filter(|(_, raster)| raster.used != self.epoch)
            .map(|(key, raster)| (raster.used.max(raster.expected), key.clone()))
            .collect();
        old.sort_unstable_by_key(|(age, _)| *age);
        let mut dropped = Vec::new();
        for (_, key) in old {
            if self.images.len() <= CACHE_LIMIT && self.bytes <= RASTER_BYTES {
                break;
            }
            if let Some(raster) = self.images.remove(&key) {
                dropped.extend(self.release(raster));
            }
        }
        dropped
    }

    fn load(
        &mut self,
        owner: gpui::AnyWindowHandle,
        keys: Vec<IconKey>,
        speculative: bool,
        cx: &mut Context<Self>,
    ) {
        self.loading = true;
        // Keep the request until the worker resolves it, including on failure.
        let job = Arc::new(keys);
        let receive = self
            .worker
            .load(self.decoders.pool.clone(), job.clone(), speculative);
        cx.spawn(async move |this, cx| {
            let result = receive.await;
            let _ = this.update(cx, |icons, cx| {
                icons.loading = false;
                let keys = Arc::unwrap_or_clone(job);
                let decoded = result.unwrap_or_else(|_| vec![(None, false); keys.len()]);
                let now = Instant::now();
                let mut wake_after = [false; CLOUD_RETRY_MS.len()];
                for (key, (image, pending)) in keys.into_iter().zip(decoded) {
                    if speculative {
                        if let Some(image) = image {
                            icons.insert_ahead(key, image);
                        }
                        continue;
                    }
                    let retries = icons.images.get(&key).map_or(0, |raster| raster.retries);
                    if let Some(old) = icons.insert(key.clone(), image) {
                        cx.drop_image(old, None);
                    }
                    if pending && let Some(&ms) = CLOUD_RETRY_MS.get(usize::from(retries)) {
                        let delay = Duration::from_millis(ms);
                        let raster = icons.images.get_mut(&key).unwrap();
                        raster.retries = retries + 1;
                        raster.retry_at = Some(now + delay);
                        wake_after[usize::from(retries)] = true;
                    }
                }
                for (attempt, _) in wake_after.into_iter().enumerate().filter(|(_, wake)| *wake) {
                    let delay = Duration::from_millis(CLOUD_RETRY_MS[attempt]);
                    cx.spawn(async move |_, cx| {
                        cx.background_executor().timer(delay).await;
                        let _ = owner.update(cx, |_, window, _| window.refresh());
                    })
                    .detach();
                }
                for image in icons.evict() {
                    // Release GPU atlas tiles too, once back outside a window update.
                    cx.drop_image(image, None);
                }
                // A negative result is also a completed batch. Otherwise one set of
                // unsupported files can prevent every subsequent icon from loading.
                icons.pump((!speculative).then_some(owner), cx);
            });
        })
        .detach();
    }
}

// Several apartments can arrive here together on the first listing.
// Let Windows create its process image lists once before asking for
// indices. Only the initialization is shared. COM objects stay local.
fn prepare_image_lists() {
    use windows::Win32::UI::Shell::SHIL_LARGE;
    static READY: std::sync::Once = std::sync::Once::new();
    READY.call_once(|| {
        let _ = unsafe { SHGetImageList::<IImageList>(SHIL_LARGE as i32) };
    });
}

/// A synthetic name and USEFILEATTRIBUTES resolve just the class. No file
/// is opened and both the index and icon paths ask about the same name.
fn type_info(key: &IconKey, flags: SHGFI_FLAGS) -> Option<SHFILEINFOW> {
    prepare_image_lists();
    let mut name = OsString::from("item");
    if !key.extension.is_empty() {
        name.push(".");
        name.push(&key.extension);
    }
    let wide: Vec<_> = name.encode_wide().chain([0]).collect();
    let mut info = SHFILEINFOW::default();
    let attributes = if key.folder {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        FILE_ATTRIBUTE_NORMAL
    };
    let result = unsafe {
        SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            attributes,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_USEFILEATTRIBUTES | flags,
        )
    };
    (result != 0).then_some(info)
}

fn system_icon_index(key: &IconKey) -> Option<i32> {
    use windows::Win32::UI::Shell::{SHGFI_PIDL, SHParseDisplayName};

    if let Some(place) = &key.place {
        prepare_image_lists();
        let name: Vec<_> = place.encode_wide().chain([0]).collect();
        let mut id_list = std::ptr::null_mut();
        if unsafe { SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut id_list, 0, None) }.is_ok()
            && !id_list.is_null()
        {
            let mut info = SHFILEINFOW::default();
            let found = unsafe {
                SHGetFileInfoW(
                    PCWSTR(id_list.cast()),
                    Default::default(),
                    Some(&mut info),
                    size_of::<SHFILEINFOW>() as u32,
                    SHGFI_SYSICONINDEX | SHGFI_PIDL,
                )
            };
            unsafe { CoTaskMemFree(Some(id_list.cast())) };
            if found != 0 {
                return Some(info.iIcon);
            }
        }
        // A missing directory still has a stock folder icon. A specific
        // application, link or other named item needs its own artwork.
        if !key.folder {
            return None;
        }
    }
    Some(type_info(key, SHGFI_SYSICONINDEX)?.iIcon)
}

/// The Shell's small bitmap for one image list entry, which is loaded with the Shell and so
/// answers at once. None when the entry has no artwork of about this size.
fn system_list_icon(index: i32, size: IconSize, factory: &IWICImagingFactory) -> Option<RgbaImage> {
    use windows::Win32::UI::Shell::{SHIL_EXTRALARGE, SHIL_LARGE, SHIL_SMALL};
    let kind = match size.source() {
        Source::Small => SHIL_SMALL,
        Source::Large => SHIL_LARGE,
        Source::ExtraLarge => SHIL_EXTRALARGE,
        Source::Jumbo => SHIL_JUMBO,
    };
    let list: IImageList = unsafe { SHGetImageList(kind as i32) }.ok()?;
    let icon = OwnedIcon(unsafe { list.GetIcon(index, ILD_TRANSPARENT.0) }.ok()?);
    let bitmap = unsafe { factory.CreateBitmapFromHICON(icon.0).ok()? };
    icon_pixels(factory, &bitmap.cast::<IWICBitmapSource>().ok()?, size)
        .filter(|image| kind != SHIL_JUMBO || !cornered(image))
}

/// The jumbo list keeps an icon that has only small frames as it is, in the upper left corner of
/// an otherwise empty picture.
fn cornered(image: &RgbaImage) -> bool {
    alpha_bounds(image).is_some_and(|(_, _, right, bottom)| {
        (right + 1) * 2 <= image.width() && (bottom + 1) * 2 <= image.height()
    })
}

/// What the Shell's own bitmaps depend on beyond the key: the build that draws them and the icon
/// sizes the display asks for, so a cache from another build or another scaling is never served.
fn stamp() -> &'static str {
    use std::sync::OnceLock;

    static STAMP: OnceLock<String> = OnceLock::new();
    STAMP.get_or_init(|| {
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXICON, SM_CXSMICON};

        let build = registry_text(
            "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion",
            "CurrentBuildNumber",
        )
        .unwrap_or_default();
        let (large, small) =
            unsafe { (GetSystemMetrics(SM_CXICON), GetSystemMetrics(SM_CXSMICON)) };
        format!("{build}:{small}:{large}")
    })
}

/// One string value from the registry, for the stamps above.
fn registry_text(key: &str, value: &str) -> Option<String> {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };

    let key: Vec<u16> = OsStr::new(key).encode_wide().chain([0]).collect();
    let value: Vec<u16> = OsStr::new(value).encode_wide().chain([0]).collect();
    let mut buffer = [0u8; 256];
    let mut length = buffer.len() as u32;
    unsafe {
        let mut opened = HKEY::default();
        if RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key.as_ptr()),
            None,
            KEY_READ,
            &mut opened,
        )
        .is_err()
        {
            return None;
        }
        let result = RegQueryValueExW(
            opened,
            PCWSTR(value.as_ptr()),
            None,
            None,
            Some(buffer.as_mut_ptr()),
            Some(&mut length),
        );
        let _ = RegCloseKey(opened);
        if result.is_err() {
            return None;
        }
    }
    let units: Vec<u16> = buffer[..length as usize]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let text = String::from_utf16_lossy(&units);
    let text = text.trim_end_matches('\0');
    (!text.is_empty()).then(|| text.to_owned())
}

fn imaging_factory() -> Option<IWICImagingFactory> {
    unsafe {
        CoCreateInstance::<_, IWICImagingFactory>(
            &CLSID_WICImagingFactory,
            None,
            CLSCTX_INPROC_SERVER,
        )
    }
    .ok()
}

/// Both the first page and the normal scroll queue use the same cache,
/// source and cloud rules. Predictions are restricted to ordinary local
/// pictures and must never leave behind a negative cache entry.
fn load_bitmap(
    key: &IconKey,
    pool: &pool::Pool,
    speculative: bool,
    session: &mut worker::Session,
    pending: &mut disk::Batch,
) -> Option<Image> {
    if speculative
        && !key
            .thumb
            .as_deref()
            .map(std::path::Path::new)
            .is_some_and(crate::shell::content::fixed_drive)
    {
        return None;
    }
    let file = disk::File::for_key(key);
    if let Some(pixels) = file.as_ref().and_then(disk::File::read) {
        return Some(pool.intern(pixels, |_| {}));
    }
    let thumbs = &mut session.thumbs;
    thumbs.local_only = speculative;
    let pixels = if speculative {
        // Recheck the file attributes immediately before the Shell call.
        thumbs.load(
            key.thumb.as_deref()?,
            key.size.pixels(),
            key.artwork,
            &session.factory,
        )?
    } else {
        load_icon(key, &session.factory, thumbs)?
    };
    Some(pool.intern(pixels, |image| {
        if let Some(file) = file {
            pending.push(file, image);
        }
    }))
}

fn load_batch(
    keys: &[IconKey],
    pool: &pool::Pool,
    speculative: bool,
    session: &mut worker::Session,
) -> Vec<(Option<Image>, bool)> {
    let mut pending = disk::Batch::default();
    pool.trim();
    let mut batch =
        (!speculative).then(|| pool::Batch::visible(keys, &session.factory, pool, &mut pending));
    let load = |key: &IconKey| {
        session.thumbs.pending = false;
        let image = if key.artwork == Artwork::Badge {
            shortcut::badge(key.size.pixels(), &session.factory)
                .map(|icon| pool.intern(icon, |_| {}))
        } else {
            batch
                .as_mut()
                .and_then(|batch| batch.lookup(key, &session.factory, pool))
                .or_else(|| load_bitmap(key, pool, speculative, session, &mut pending))
        };
        if let Some(image) = &image
            && let Some(frame) = disk::frames::FrameKey::association(key)
        {
            pending.save_frame(frame, image);
        }
        (image, session.thumbs.pending)
    };
    let images = keys.iter().map(load).collect();
    pending.submit();
    images
}

struct OwnedIcon(HICON);
impl Drop for OwnedIcon {
    fn drop(&mut self) {
        let _ = unsafe { DestroyIcon(self.0) };
    }
}

fn load_icon(
    key: &IconKey,
    factory: &IWICImagingFactory,
    thumbs: &mut thumbnails::Batch,
) -> Option<RgbaImage> {
    // An image's own picture comes first, as Explorer draws it; a file the Shell has no
    // thumbnail for falls through to its type icon.
    if let Some(thumb) = &key.thumb
        && let Some(image) = thumbs.load(thumb, key.size.pixels(), key.artwork, factory)
    {
        return Some(image);
    }
    if program::application(key)
        && let Some(path) = key.place.as_deref().map(std::path::Path::new)
        && program::local_file(path).is_some()
        && let Some(image) = program::frame(key, path, factory)
    {
        return Some(image);
    }
    // For a film without a picture Explorer asks for the icon in the size of that picture,
    // which Windows draws from another frame than the list of icons has.
    if let Some(film) = &key.thumb
        && key.place.is_none()
        && crate::shell::content::video_type(&key.extension)
        && let Some(image) = load_place(film, key.size, factory)
    {
        return Some(image);
    }
    load_type(key, factory)
}

fn load_type(key: &IconKey, factory: &IWICImagingFactory) -> Option<RgbaImage> {
    // A place is an item the Shell knows by name, not a file type, so it is asked about by
    // path before the synthetic basename below is considered.
    // Preserve the distinction between a thumbnail and the file type icon.
    if key.artwork == Artwork::Gallery {
        return None;
    }
    if let Some(place) = &key.place {
        let result = load_place(place, key.size, factory);
        if result.is_some() || !key.folder {
            return result;
        }
        // When a destination goes offline, resolve the directory class
        // without probing the missing path again.
    }
    // The big layouts come from the Shell's jumbo image list, which carries the 256-pixel
    // artwork Explorer draws; the plain icon calls only reach the 32-pixel bitmap, which
    // looks soft the moment a cell is drawn larger than that.
    let source = key.size.source();
    let size = match source {
        Source::Small => SHGFI_SMALLICON | SHGFI_ICON,
        Source::Large => SHGFI_LARGEICON | SHGFI_ICON,
        Source::ExtraLarge | Source::Jumbo => SHGFI_SYSICONINDEX,
    };
    let info = type_info(key, size)?;
    if matches!(source, Source::ExtraLarge | Source::Jumbo) {
        return system_list_icon(info.iIcon, key.size, factory)
            .or_else(|| load_framed(key, factory));
    }
    let icon = info.hIcon;
    if icon.is_invalid() {
        return None;
    }
    let icon = OwnedIcon(icon);

    unsafe {
        let bitmap = factory.CreateBitmapFromHICON(icon.0).ok()?;
        icon_pixels(factory, &bitmap.cast().ok()?, key.size)
    }
}

/// The icon of a type that has none of this size. Explorer shows the largest there is in the
/// middle of a thin frame, which the Shell draws. It asks about a made-up file of the type.
fn load_framed(key: &IconKey, factory: &IWICImagingFactory) -> Option<RgbaImage> {
    use crate::shell::items::Pidl;
    use windows::Win32::UI::Shell::{SHCreateItemFromIDList, SHSimpleIDListFromPath};
    if key.folder {
        return None;
    }
    let mut name = OsString::from(r"C:\item.");
    name.push(&key.extension);
    let name = windows::core::HSTRING::from(name.as_os_str());
    let id = Pidl(unsafe { SHSimpleIDListFromPath(&name) });
    if id.0.is_null() {
        return None;
    }
    let item = unsafe { SHCreateItemFromIDList(id.0) }.ok()?;
    item_pixels(&item, key.size.pixels().min(256) as i32, key.size, factory)
}

/// The prefix that marks a place asked about by its known-folder description.
const KNOWN_FOLDER: &str = "knownfolder:";
/// The prefix that marks an icon asked for by the resource the registry names for it.
const RESOURCE: &str = "resource:";

/// The icon name for a known folder: the identifier Windows keeps it under, rather than a
/// path, so the pane draws the icon Windows declares for it.
pub(crate) fn known_folder(id: &str) -> String {
    format!("{KNOWN_FOLDER}{{{id}}}")
}

/// One item's own icon, asked for by parsing name. The Shell resolves a known folder, a
/// drive or a namespace this way, which is how a place gets Explorer's coloured bitmap.
fn load_place(name: &OsStr, size: IconSize, factory: &IWICImagingFactory) -> Option<RgbaImage> {
    use windows::Win32::UI::Shell::SHCreateItemFromParsingName;
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXICON, SM_CXSMICON};

    if let Some(id) = name
        .to_str()
        .and_then(|name| name.strip_prefix(KNOWN_FOLDER))
    {
        return load_known_folder(id, size, factory);
    }
    let edge = match size.source() {
        Source::Small => unsafe { GetSystemMetrics(SM_CXSMICON) },
        Source::Large => unsafe { GetSystemMetrics(SM_CXICON) },
        Source::ExtraLarge => 48,
        // Ask the Shell to compose its fallback frame at the requested
        // size. Scaling a padded jumbo image also shrinks the artwork.
        Source::Jumbo => size.pixels().min(256) as i32,
    };
    if let Some(resource) = name.to_str().and_then(|name| name.strip_prefix(RESOURCE)) {
        return load_resource(resource, size.pixels().min(256), factory);
    }
    let wide: Vec<u16> = name.encode_wide().chain([0]).collect();
    let item = unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }.ok()?;
    item_pixels(&item, edge, size, factory)
}

fn item_pixels(
    item: &windows::Win32::UI::Shell::IShellItemImageFactory,
    edge: i32,
    size: IconSize,
    factory: &IWICImagingFactory,
) -> Option<RgbaImage> {
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{DeleteObject, HPALETTE};
    use windows::Win32::UI::Shell::{SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT};
    unsafe {
        let bitmap = item
            .GetImage(
                SIZE { cx: edge, cy: edge },
                SIIGBF_ICONONLY | SIIGBF_RESIZETOFIT,
            )
            .ok()?;
        // WIC reads the bitmap before the Shell's handle is released.
        let source = factory
            .CreateBitmapFromHBITMAP(bitmap, HPALETTE(std::ptr::null_mut()), WICBitmapUseAlpha)
            .ok()
            .and_then(|source| source.cast::<IWICBitmapSource>().ok());
        // The Shell's own bitmap is drawn as it comes: Explorer paints these same bitmaps, and
        // each icon's artwork already carries whatever margin it wants.
        let pixels = source.and_then(|source| icon_pixels(factory, &source, size));
        let _ = DeleteObject(bitmap.into());
        pixels
    }
}

/// The path a Shell icon resource names, with the environment variables it may hold replaced:
/// Windows writes some of these values as variables rather than as full paths.
fn expanded(path: &str) -> Option<Vec<u16>> {
    use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
    let source: Vec<u16> = OsStr::new(path).encode_wide().chain([0]).collect();
    unsafe {
        let needed = ExpandEnvironmentStringsW(PCWSTR(source.as_ptr()), None);
        if needed == 0 {
            return None;
        }
        let mut buffer = vec![0u16; needed as usize];
        ExpandEnvironmentStringsW(PCWSTR(source.as_ptr()), Some(&mut buffer));
        let end = buffer
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(buffer.len());
        buffer.truncate(end);
        Some(buffer)
    }
}

/// The icon Windows declares for a known folder. Explorer's pane draws this rather than the
/// folder's own icon, so the artwork survives a folder that has been moved - as OneDrive moves
/// these - and left without the mark that makes the Shell read the folder's desktop.ini.
fn load_known_folder(id: &str, size: IconSize, factory: &IWICImagingFactory) -> Option<RgbaImage> {
    let key =
        format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\FolderDescriptions\{id}");
    let resource = registry_text(&key, "Icon")?;
    // The transparent margins are part of each frame's DPI-specific layout.
    load_resource(&resource, size.pixels().min(256), factory)
}

/// Frames a picture for the preview pane, whose size is given in device pixels.
/// It needs an apartment and time, so never call it from the window's thread.
pub(crate) fn mount(
    image: &RgbaImage,
    pane: (u32, u32),
    scale: f32,
    treatment: crate::shell::preview::Treatment,
) -> Option<Mounted> {
    let factory = imaging_factory()?;
    adornment::Frames::default().mount(image, pane, scale, treatment, &factory)
}

/// An icon the registry names by resource: a file, then after a comma the icon within it,
/// negative when it names a resource rather than a position. The frame is asked for at the
/// size it is drawn, since Windows keeps separate artwork for each size.
fn load_resource(
    resource: &str,
    pixels_wanted: u32,
    factory: &IWICImagingFactory,
) -> Option<RgbaImage> {
    if let Some(path) = small::picture(resource.trim(), pixels_wanted) {
        return picture_pixels(&path, pixels_wanted, factory);
    }
    let (file, index) = resource.trim().rsplit_once(',')?;
    let index = index.trim().parse::<i32>().ok()?;
    let file = expanded(file.trim().trim_matches('"'))?;
    resource_pixels(file, index, pixels_wanted, factory)
}

/// The picture a package has for itself, which is larger than any menu shows it.
fn picture_pixels(
    path: &std::path::Path,
    side: u32,
    factory: &IWICImagingFactory,
) -> Option<RgbaImage> {
    use windows::Win32::{
        Foundation::GENERIC_READ, Graphics::Imaging::WICDecodeMetadataCacheOnDemand,
    };
    let source = unsafe {
        factory
            .CreateDecoderFromFilename(
                &windows::core::HSTRING::from(path),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .and_then(|decoder| decoder.GetFrame(0))
            .ok()?
            .cast::<IWICBitmapSource>()
            .ok()?
    };
    scaled_pixels(factory, &source, side, side)
}

fn resource_pixels(
    mut file: Vec<u16>,
    index: i32,
    pixels_wanted: u32,
    factory: &IWICImagingFactory,
) -> Option<RgbaImage> {
    use windows::Win32::UI::Shell::SHDefExtractIconW;
    file.push(0);
    unsafe {
        let mut large = HICON::default();
        SHDefExtractIconW(
            PCWSTR(file.as_ptr()),
            index,
            0,
            Some(&mut large),
            None,
            pixels_wanted,
        )
        .ok()
        .ok()?;
        if large.is_invalid() {
            return None;
        }
        let icon = OwnedIcon(large);
        let bitmap = factory.CreateBitmapFromHICON(icon.0).ok()?;
        let source = bitmap.cast::<IWICBitmapSource>().ok()?;
        pixels(factory, &source)
    }
}

/// The rectangle one bitmap's opaque pixels occupy, or None when nothing is drawn.
fn alpha_bounds(image: &RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let (width, height) = image.dimensions();
    let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
    for (x, y, pixel) in image.enumerate_pixels() {
        if pixel[3] > 8 {
            left = left.min(x);
            top = top.min(y);
            right = right.max(x);
            bottom = bottom.max(y);
        }
    }
    (left <= right && top <= bottom).then_some((left, top, right, bottom))
}

/// Downsample once on the Shell thread. Sampling a jumbo (256px) icon
/// directly in the GPU's bilinear shader aliases fine details at non-integer
/// scales. Fant averages the actual area covered by each destination pixel.
fn icon_pixels(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    size: IconSize,
) -> Option<RgbaImage> {
    let (mut width, mut height) = (0, 0);
    unsafe { source.GetSize(&mut width, &mut height) }.ok()?;
    if width == height
        && width > size.pixels()
        && width <= 2048
        && let Some(bitmap) = scaled_pixels(factory, source, size.pixels(), size.pixels())
    {
        return Some(bitmap);
    }
    pixels(factory, source)
}

fn scaled_pixels(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    width: u32,
    height: u32,
) -> Option<RgbaImage> {
    use windows::Win32::Graphics::Imaging::WICBitmapInterpolationModeFant;
    unsafe {
        let scaler = factory.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(source, width, height, WICBitmapInterpolationModeFant)
            .ok()?;
        pixels(factory, &scaler.cast().ok()?)
    }
}

/// GPUI uses straight BGRA bytes in a RenderImage, as in the preview renderer.
fn pixels(factory: &IWICImagingFactory, source: &IWICBitmapSource) -> Option<RgbaImage> {
    unsafe {
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                source,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        let (mut width, mut height) = (0, 0);
        converter.GetSize(&mut width, &mut height).ok()?;
        if width == 0 || height == 0 || width > 2048 || height > 2048 {
            return None;
        }
        let mut bytes = vec![0; (width * height * 4) as usize];
        converter
            .CopyPixels(std::ptr::null(), width * 4, &mut bytes)
            .ok()?;
        RgbaImage::from_raw(width, height, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows leaves the 44-pixel icon of a Store app like this in its 256-pixel list. A test
    /// program is given it enlarged instead, so the list itself cannot be asked here.
    #[test]
    fn an_icon_left_in_the_corner_is_not_artwork_of_that_size() {
        let drawn = |left: u32, top: u32, side: u32| {
            RgbaImage::from_fn(256, 256, |x, y| {
                let inside = (left..left + side).contains(&x) && (top..top + side).contains(&y);
                Rgba([240, 120, 0, if inside { 255 } else { 0 }])
            })
        };
        for (left, top, side, corner) in [
            (0, 0, 44, true),
            (0, 0, 48, true),
            (0, 0, 128, true),
            (0, 0, 129, false),
            (0, 0, 256, false),
            (104, 104, 48, false),
            (0, 200, 48, false),
        ] {
            let list = drawn(left, top, side);
            assert_eq!(cornered(&list), corner, "{left} {top} {side}");
            let small = imageops::resize(&list, 96, 96, imageops::FilterType::Triangle);
            if side != 128 {
                assert_eq!(cornered(&small), corner, "{left} {top} {side} at 96");
            }
        }
        assert!(!cornered(&RgbaImage::new(96, 96)));
    }

    #[test]
    #[ignore = "Set RSEXPLORER_MEASURE_PICTURES to a local folder of test PNGs"]
    fn measure_picture_pipeline() {
        use std::time::Instant;
        let Some(root) = std::env::var_os("RSEXPLORER_MEASURE_PICTURES") else {
            return;
        };
        let _apartment = crate::shell::Apartment::initialize().unwrap();
        let factory: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .unwrap();
        let mut thumbs = thumbnails::Batch::default();
        let mut files = std::fs::read_dir(root)
            .unwrap()
            .flatten()
            .filter(|file| {
                file.path()
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("png"))
            })
            .map(|file| file.path())
            .collect::<Vec<_>>();
        files.sort_unstable();
        files.truncate(108);
        let keys = files
            .iter()
            .map(|path| {
                IconKey::for_path(
                    path,
                    false,
                    std::fs::metadata(path).unwrap().modified().ok(),
                    48.,
                    2.,
                )
            })
            .collect::<Vec<_>>();
        assert!(!keys.is_empty());
        for _ in 0..3 {
            let measure = |name: &str, mut action: Box<dyn FnMut(&IconKey) + '_>| {
                let start = Instant::now();
                for key in &keys {
                    action(key);
                }
                eprintln!("{name} {} {:?}", keys.len(), start.elapsed());
            };
            measure(
                "shell",
                Box::new(|key| {
                    std::hint::black_box(
                        thumbs
                            .load(
                                key.thumb.as_deref().unwrap(),
                                256,
                                Artwork::Gallery,
                                &factory,
                            )
                            .unwrap(),
                    );
                }),
            );
            let mut results = Vec::new();
            measure(
                "framed",
                Box::new(|key| {
                    let pixels = load_icon(key, &factory, &mut thumbs).unwrap();
                    results.push(Arc::new(RenderImage::new([Frame::new(pixels)])));
                }),
            );
            let then = Instant::now();
            for (key, pixels) in keys.iter().zip(results.iter()) {
                disk::write(key, pixels);
            }
            eprintln!("write {:?}", then.elapsed());
            measure(
                "read",
                Box::new(|key| {
                    assert!(disk::read(key).is_some());
                }),
            );
        }
    }

    #[test]
    fn scaling_composited_folder_art_preserves_clear_corners() {
        let mut picture = RgbaImage::new(256, 256);
        for y in 32..224 {
            for x in 24..232 {
                picture.put_pixel(x, y, Rgba([255, 255, 255, 255]));
            }
        }
        let icon = adornment::folder(picture, 192);
        assert_eq!(icon.get_pixel(10, 10)[3], 0);
        assert_eq!(icon.get_pixel(24, 96)[3], 255);
    }

    #[test]
    fn standard_icon_slots_prefer_native_frames_at_any_dpi() {
        for (points, scale) in [
            (16., 3.),
            (32., 2.),
            (48., 1.),
            (48., 1.25),
            (48., 1.5),
            (48., 1.75),
            (48., 2.),
            (48., 3.),
        ] {
            assert!(IconSize::new(points, scale).frame());
        }
        assert!(!IconSize::new(96., 2.).frame());
    }

    #[test]
    fn scaled_tiles_and_large_icons_do_not_alias_in_the_cache() {
        let tile = IconSize::new(48., 2.);
        let large = IconSize::new(96., 1.);
        assert_eq!(tile.pixels(), large.pixels());
        assert_eq!(tile.capacity(RASTER_BYTES), large.capacity(RASTER_BYTES));
        assert!(tile.frame() && !large.frame());
        let keys = [tile, large].map(|size| IconKey::for_extension(OsStr::new("doc"), size));
        assert_eq!(HashSet::from(keys).len(), 2);
    }

    #[test]
    fn preloaded_scroll_can_retire_offscreen_images() {
        let mut cache = ShellIcons::default();
        for row in 0..64 {
            cache.begin_paint();
            let key = IconKey::place(&row.to_string(), IconSize::physical(256));
            let image = Arc::new(RenderImage::new([Frame::new(RgbaImage::new(256, 256))]));
            cache.insert(key.clone(), Some(image));
            cache.evict();
            cache.painting = false;
            assert!(cache.images.contains_key(&key));
            assert!(cache.bytes <= RASTER_BYTES);
        }
        assert!(
            !cache
                .images
                .contains_key(&IconKey::place("0", IconSize::physical(256)))
        );
    }

    #[test]
    fn a_full_photo_grid_and_the_rows_ahead_share_one_raster_budget() {
        for side in [48, 64, 96, 120, 144, 168, 192, 224, 256, 384, 512] {
            let size = IconSize::physical(side);
            assert!((size.initial() + size.ahead()) * 4 * (side as usize).pow(2) <= RASTER_BYTES);
            if side == 192 {
                assert!(size.initial() >= 30 && size.ahead() >= 18);
            }
        }
    }

    #[test]
    fn next_rows_survive_a_scroll_even_when_the_first_frame_was_prefetched() {
        let mut cache = ShellIcons::default();
        let key = |i: usize| IconKey::place(&i.to_string(), IconSize::physical(192));
        let image = || Arc::new(RenderImage::new([Frame::new(RgbaImage::new(192, 192))]));
        // Five visible rows, three prepared. A partial first notch moves
        // two rows and leaves one already prepared row ahead of the view.
        cache.begin_paint();
        for i in 1..=48 {
            cache.insert(key(i), Some(image()));
        }
        cache.painting = false;
        cache.begin_paint();
        for i in 13..=42 {
            cache.images.get_mut(&key(i)).unwrap().used = cache.epoch;
        }
        cache.anticipate(&(43..=60).map(key).collect::<Vec<_>>());
        for i in 49..=60 {
            cache.insert_ahead(key(i), image());
            cache.evict();
        }
        assert!(cache.bytes <= RASTER_BYTES);
        for i in 13..=60 {
            assert!(cache.images.contains_key(&key(i)), "lost preview {i}");
        }
        // A viewport can itself use the budget. Drop the optional work
        // first even when all requests were made in this same paint.
        for i in 61..=86 {
            cache.insert(key(i), Some(image()));
        }
        cache.evict();
        assert!(cache.bytes <= RASTER_BYTES);
        assert!((43..=60).all(|i| !cache.images.contains_key(&key(i))));
        assert!((13..=42).all(|i| cache.images.contains_key(&key(i))));
    }

    #[test]
    fn opening_a_folder_never_waits_for_individual_items() {
        use crate::listing::Record;
        let entries = [
            Record::file(r"D:\cloud\Link.lnk".into(), false, None, None, true),
            Record::file(r"D:\cloud\Other".into(), true, None, None, true),
            Record::file(r"D:\cloud\File.txt".into(), false, None, None, true),
            Record::file(r"D:\cloud\two.TXT".into(), false, None, None, true),
            Record::file(r"D:\cloud\Picture.png".into(), false, None, None, true),
            Record::file(r"D:\cloud\App.exe".into(), false, None, None, true),
        ];
        for (points, scale) in [(16., 1.), (16., 1.25), (48., 2.), (96., 1.5)] {
            let size = IconSize::new(points, scale);
            let keys = FirstIcons::classes(&entries, points, scale, HashSet::new());
            assert!(
                keys == [
                    IconKey::document(size),
                    IconKey::folder(size),
                    IconKey::for_extension(OsStr::new("txt"), size),
                    IconKey::for_extension(OsStr::new("png"), size),
                ]
            );
            let known = keys.into_iter().collect();
            assert!(FirstIcons::classes(&entries, points, scale, known).is_empty());
            for entry in &entries {
                let key = IconKey::new(entry, points, scale).in_row(if points < 32. {
                    Artwork::Inline
                } else {
                    Artwork::Grid
                });
                let stock = key.stock().unwrap();
                assert_eq!(stock.folder, entry.is_dir);
                assert!(stock.stock().is_none() && stock.thumb.is_none() && stock.place.is_none());
            }
            assert!(IconKey::shortcut_badge(points, scale).stock().is_none());
            assert!(IconKey::resource("status", size).stock().is_none());
            assert!(
                IconKey::picture(OsStr::new("a.png"), points, scale, None)
                    .stock()
                    .is_none()
            );
        }
    }

    #[test]
    fn picture_grid_uses_the_registered_type_before_first_preview() {
        use crate::listing::Record;
        let entries =
            ["one.PNG", "two.png"].map(|name| Record::file(name.into(), false, None, None, false));
        let first = FirstIcons::classes(&entries, 96., 2., HashSet::new());
        assert!(
            first
                == [IconKey::for_extension(
                    OsStr::new("png"),
                    IconSize::physical(192)
                )]
        );
        let mix =
            ["one.jpg", "two.png"].map(|name| Record::file(name.into(), false, None, None, false));
        let keys = FirstIcons::classes(&mix, 96., 2., HashSet::new());
        assert!(keys.first() == Some(&IconKey::document(IconSize::physical(192))));
    }

    #[test]
    fn stock_images_precede_file_associations_even_on_a_tall_screen() {
        use crate::listing::Record;
        let mut entries: Vec<_> = (0..60)
            .map(|i| Record::file(format!("Sample.kind{i}").into(), false, None, None, false))
            .collect();
        entries.push(Record::file("Folder".into(), true, None, None, false));
        let keys = FirstIcons::classes(&entries, 16., 1., HashSet::new());
        assert!(keys[0] == IconKey::document(IconSize::physical(16)));
        assert!(keys[1] == IconKey::folder(IconSize::physical(16)));
        assert_eq!(keys.len(), BATCH_LIMIT + 2);
    }

    #[test]
    fn cached_file_type_never_measures_as_a_thumbnail() {
        let mut key = IconKey::for_extension(OsStr::new("png"), IconSize::physical(96));
        key.thumb = Some(OsString::from(r"D:\one.png"));
        let image = Arc::new(RenderImage::new([Frame::new(RgbaImage::new(96, 96))]));
        assert!(
            key.fallback()
                == Some(IconKey::for_extension(
                    OsStr::new("png"),
                    IconSize::physical(96)
                ))
        );
        let state = IconState::Type(image.clone());
        assert_eq!(state.slot_height(), None);
        assert!(Arc::ptr_eq(&state.ready().unwrap(), &image));
        assert!(
            IconKey::picture(OsStr::new("two.jpg"), 96., 1., None)
                .fallback()
                .is_none()
        );
    }

    #[test]
    fn newly_visible_icons_displace_old_and_failed_entries() {
        let mut cache = ShellIcons::default();
        for i in 0..CACHE_LIMIT {
            cache.insert(IconKey::place(&i.to_string(), IconSize::new(16., 2.)), None);
        }
        cache.epoch += 1;
        let next = IconKey::picture(OsStr::new("photo.jpg"), 128., 1., None);
        cache.insert(
            next.clone(),
            Some(Arc::new(RenderImage::new([Frame::new(RgbaImage::new(
                128, 64,
            ))]))),
        );
        assert!(cache.evict().is_empty());
        assert!(cache.images.contains_key(&next));
        assert_eq!(cache.images.len(), CACHE_LIMIT);
        assert_eq!(cache.bytes, 128 * 64 * 4);
    }

    #[test]
    fn pin_requests_are_limited_to_known_resources_and_local_drives() {
        let size = IconSize::new(48., 2.);
        assert!(IconKey::place(&known_folder("id"), size).local_pin());
        assert!(!IconKey::place(r"\\server\folder", size).local_pin());
        let destination = |id: &str| IconKey::destination(std::path::Path::new(id), size);
        assert!(destination(crate::listing::RECYCLE_PLACE).local_pin());
        assert!(!destination(crate::listing::NETWORK_PLACE).local_pin());
        assert!(!destination(crate::listing::LINUX_PLACE).local_pin());
        assert!(!IconKey::folder(size).local_pin());
        assert!(!IconKey::picture(OsStr::new("item.jpg"), 48., 2., None).local_pin());
    }

    #[test]
    fn sharing_a_shell_texture_tracks_the_last_user() {
        let mut cache = ShellIcons::default();
        let a = IconKey::place("a", IconSize::new(16., 2.));
        let b = IconKey::place("b", IconSize::new(16., 2.));
        let image = Arc::new(RenderImage::new([Frame::new(RgbaImage::new(32, 32))]));
        for key in [a.clone(), b.clone()] {
            assert!(cache.insert(key, Some(image.clone())).is_none());
        }
        assert_eq!(cache.bytes, 4096);
        assert!(cache.insert(a, None).is_none());
        assert_eq!(cache.bytes, 4096);
        let last = cache.insert(b, None).unwrap();
        assert!(Arc::ptr_eq(&image, &last));
        assert_eq!(cache.bytes, 0);
        assert!(cache.owners.is_empty());
    }

    #[test]
    fn layouts_only_split_picture_keys_when_the_raster_changes() {
        let key = |path: &str, side: f32| IconKey::for_path(path.as_ref(), false, None, side, 2.);
        assert!(key("text.txt", 96.) == key("other.txt", 96.));
        assert!(key("text.txt", 96.) != key("other.txt", 106.));
        let picture = key("test.png", 48.);
        assert!(picture != picture.clone().in_row(Artwork::Inline));
        assert!(picture.clone().in_row(Artwork::Grid) != picture.clone().in_row(Artwork::Fitted));
        let same_pixels = IconKey::for_path("test.png".as_ref(), false, None, 96., 1.);
        assert!(picture.in_row(Artwork::Grid) == same_pixels.in_row(Artwork::Grid));
        let image = RgbaImage::from_pixel(160, 100, Rgba([180, 100, 80, 255]));
        let center = adornment::picture(&image, 96, Artwork::Inline, None);
        let baseline = adornment::picture(&image, 96, Artwork::Caption, None);
        let grid = adornment::picture(&image, 96, Artwork::Grid, None);
        assert_eq!(grid.dimensions(), (96, 60));
        assert_eq!(grid.get_pixel(0, 0), baseline.get_pixel(0, 36));
        assert_eq!(center.dimensions(), (96, 96));
        let (_, start, _, end) = alpha_bounds(&center).unwrap();
        assert!(start.abs_diff(96 - end) <= 3);
        assert!(alpha_bounds(&baseline).unwrap().1 > start + 10);
    }

    #[test]
    fn a_shared_picture_keeps_the_right_fallback_for_each_display() {
        let path = OsStr::new("one.png");
        let pictures = [(48., 2.), (96., 1.)].map(|(points, scale)| {
            IconKey::for_path(path.as_ref(), false, None, points, scale).in_row(Artwork::Grid)
        });
        assert!(pictures[0].fallback() != pictures[1].fallback());
        assert!(pictures[0].stock() != pictures[1].stock());
        assert_eq!(HashSet::from(pictures).len(), 1);
        let gallery = [(48., 2.), (96., 1.)]
            .map(|(points, scale)| IconKey::picture(path, points, scale, None));
        assert_eq!(HashSet::from(gallery).len(), 1);
        let folders = [(48., 2.), (96., 1.)]
            .map(|(points, scale)| IconKey::for_path("Album".as_ref(), true, None, points, scale));
        assert_eq!(HashSet::from(folders).len(), 2);
    }

    #[test]
    fn thumbnail_cache_is_bounded_by_bytes_even_below_the_item_limit() {
        let mut cache = ShellIcons::default();
        for i in 0..40 {
            let image = Arc::new(RenderImage::new([Frame::new(RgbaImage::new(512, 512))]));
            cache.insert(
                IconKey::place(&i.to_string(), IconSize::new(48., 2.)),
                Some(image.clone()),
            );
            cache.epoch += 1;
        }
        assert_eq!(cache.evict().len(), 40 - RASTER_BYTES / (512 * 512 * 4));
        assert_eq!(cache.bytes, RASTER_BYTES);
        assert!(
            cache
                .images
                .contains_key(&IconKey::place("39", IconSize::new(48., 2.)))
        );
    }

    /// A bitmap kept for the next run comes back as it went in, which is what lets a window open
    /// with the Shell's larger icons instead of drawing nothing until they are read again.
    #[test]
    fn a_kept_bitmap_comes_back() {
        // A place the Shell never names, so the bitmap this test keeps can never be drawn for a
        // real item.
        let key = IconKey::place("::rsexplorer-icon-cache-test", IconSize::new(48., 2.));
        let image =
            RgbaImage::from_fn(4, 3, |x, y| Rgba([(x * 7) as u8, (y * 11) as u8, 128, 255]));
        disk::write(
            &key,
            &Arc::new(RenderImage::new([Frame::new(image.clone())])),
        );
        assert_eq!(disk::read(&key), Some(image));
    }
}
