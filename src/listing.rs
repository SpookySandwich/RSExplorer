use crate::locale::{Text, tr};
use crate::shell::windows_error;
use crate::shell::{rights::Rights, types::Suffix};
use windows::Win32::Foundation::{
    ERROR_BAD_NETPATH, ERROR_CANCELLED, ERROR_NO_UNICODE_TRANSLATION,
};
pub(crate) mod directory;
pub(crate) mod groups;
pub(crate) mod names;
pub(crate) mod paths;
mod places;
pub(crate) mod roots;
pub(crate) mod sources;
pub(crate) mod types;
pub(crate) mod zip;
pub(crate) use places::{
    CONTROL_PANEL, DESKTOP_PLACE, GALLERY_PLACE, HOME_PLACE, LINUX_PLACE, NETWORK_PLACE,
    RECYCLE_PLACE, namespace_name, namespace_path, on_device, shell_namespace, shown_by_windows,
};
pub(crate) use sources::{Fields, OwnField, Source};
use std::borrow::Cow;
use std::cmp::Ordering;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::MetadataExt;
use std::path::{self, Component, Path, PathBuf, Prefix};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::time::SystemTime;
pub(crate) use types::extension;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Globalization::{
    CSTR_EQUAL, CSTR_GREATER_THAN, CSTR_LESS_THAN, CompareStringEx, NORM_IGNORECASE,
    SORT_DIGITSASNUMBERS,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM, GetLogicalDrives,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Videos, KF_FLAG_DONT_VERIFY,
};
use windows::core::{GUID, HRESULT, PCWSTR, PWSTR};

/// Entries are immutable snapshots. Sorting, filtering and live search share
/// metadata, file paths and in-flight provider state without copying them.
pub type Entry = Arc<Record>;

/// Keep the metadata Windows supplied during enumeration. A directory
/// entry borrows its name from the path, leaving space for the other
/// timestamps. Shell pages use that space for a localized display label.
#[derive(Debug, Default)]
pub enum Details {
    #[default]
    Unknown,
    Label(Box<str>),
    /// A library, which goes by a name of its own rather than its file's.
    Library(Place),
    /// A link supplied by the desktop namespace, not a file in either
    /// desktop directory. Its target may itself be an ordinary folder.
    Place(Place),
    /// Something inside this compressed folder. It has a parsing name and no file, so
    /// nothing that works on files may be given its path.
    Member(Member),
    Disk {
        created: u64,
        accessed: u64,
        flags: u32,
        /// What Windows calls a folder that goes by another name than its directory's.
        label: Option<Box<str>>,
    },
}

/// A place of the Shell's own goes by the name it has there.
#[derive(Debug)]
pub struct Place {
    name: Box<str>,
    rights: Rights,
}

/// What is known of something inside a compressed folder, beyond what every file has.
#[derive(Debug)]
pub struct Member {
    archive: Arc<Path>,
    /// What it has in the columns only its own kind of folder has, such as Ratio.
    cells: Box<[(SortColumn, crate::shell::columns::Value)]>,
}

#[derive(Debug)]
pub struct Record {
    pub path: PathBuf,
    pub details: Details,
    pub is_dir: bool,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    pub kind: Arc<str>,
    /// Whether its extension is part of the name on screen, as Windows has it for the type.
    pub(crate) suffix: Suffix,
    /// What the folder's sync provider says of the item (System.StorageProviderState), for
    /// Explorer's Status column. None outside a folder a provider such as OneDrive owns.
    pub sync: Option<std::sync::OnceLock<u32>>,
}

impl Record {
    pub(crate) fn hidden(&self) -> bool {
        matches!(self.details,Details::Disk{flags,..} if flags&FILE_ATTRIBUTE_HIDDEN.0!=0)
    }

    pub(crate) fn is_place(&self) -> bool {
        matches!(self.details, Details::Place(_))
    }

    pub(crate) fn is_library(&self) -> bool {
        matches!(self.details, Details::Library(_))
    }

    /// What may be done with a place or a library. An ordinary file has no limits of its own.
    pub(crate) fn rights(&self) -> Option<Rights> {
        match &self.details {
            Details::Place(place) | Details::Library(place) => Some(place.rights),
            _ => None,
        }
    }

    /// The compressed folder this is inside of.
    pub(crate) fn archive(&self) -> Option<&Path> {
        match &self.details {
            Details::Member(member) => Some(&member.archive),
            _ => None,
        }
    }

    /// What a compressed folder has for this in a column of its own.
    pub(crate) fn cell(&self, field: SortColumn) -> Option<&crate::shell::columns::Value> {
        let Details::Member(member) = &self.details else {
            return None;
        };
        let (_, value) = member.cells.iter().find(|(column, _)| *column == field)?;
        Some(value)
    }

    pub(crate) fn shortcut(&self) -> bool {
        !self.is_dir && self.suffix.link
    }

    /// It goes by another name than its file's.
    fn labelled(&self) -> bool {
        matches!(
            self.details,
            Details::Label(_) | Details::Disk { label: Some(_), .. }
        )
    }

    pub fn name(&self) -> &str {
        match &self.details {
            Details::Label(label)
            | Details::Disk {
                label: Some(label), ..
            } => return label,
            Details::Place(place) | Details::Library(place) => return &place.name,
            _ => {}
        }
        self.path
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or_default()
    }
    pub(crate) fn file(
        path: PathBuf,
        is_dir: bool,
        size: Option<u64>,
        modified: Option<SystemTime>,
        provider: bool,
    ) -> Entry {
        Self::build(path, is_dir, size, modified, provider, Details::Unknown)
    }
    /// `path` must be Unicode. A replacement name could not say which archive this is in.
    pub(crate) fn member(
        archive: Arc<Path>,
        path: PathBuf,
        is_dir: bool,
        size: Option<u64>,
        modified: Option<SystemTime>,
        cells: Vec<(SortColumn, crate::shell::columns::Value)>,
    ) -> Entry {
        debug_assert!(path.to_str().is_some());
        Self::build(
            path,
            is_dir,
            size,
            modified,
            false,
            Details::Member(Member {
                archive,
                cells: cells.into(),
            }),
        )
    }
    fn from_disk(
        mut path: PathBuf,
        size: u64,
        modified: u64,
        created: u64,
        accessed: u64,
        flags: u32,
        provider: bool,
    ) -> Entry {
        if matches!(
            path.as_os_str().as_encoded_bytes().last(),
            Some(b'.' | b' ')
        ) && let Cow::Owned(exact) = exact_path(&path)
        {
            path = exact;
        }
        let is_dir = flags & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
        let label = is_dir.then(|| names::listed(&path, flags)).flatten();
        Self::build(
            path,
            is_dir,
            (!is_dir).then_some(size),
            crate::shell::folder::time_from_ticks(modified),
            provider,
            Details::Disk {
                created,
                accessed,
                flags,
                label: label.map(String::into_boxed_str),
            },
        )
    }
    fn build(
        path: PathBuf,
        is_dir: bool,
        size: Option<u64>,
        modified: Option<SystemTime>,
        provider: bool,
        mut details: Details,
    ) -> Entry {
        if let Some(name) = path.file_name().filter(|name| name.to_str().is_none()) {
            details = Details::Label(name.to_string_lossy().into_owned().into_boxed_str());
        }
        let types::Type { name, suffix } = types::of(&path, is_dir);
        Arc::new(Self {
            details,
            kind: name,
            suffix,
            path,
            is_dir,
            size,
            modified,
            sync: provider.then(std::sync::OnceLock::new),
        })
    }
    pub(crate) fn sync_state(&self) -> Option<u32> {
        self.sync.as_ref()?.get().copied()
    }
    pub(crate) fn set_sync_state(&self, state: u32) {
        if let Some(sync) = &self.sync {
            let _ = sync.set(state);
        }
    }
    pub(crate) fn sync_pending(&self) -> bool {
        self.sync
            .as_ref()
            .is_some_and(|value| value.get().is_none())
    }
    /// Only the visible portion is editable. Keep any suppressed suffix separate
    /// from the selection so typing a new base name preserves the file type.
    pub(crate) fn rename_parts(&self, show_extensions: bool) -> (String, usize, String) {
        if self.rights().is_some() {
            return (self.name().to_owned(), self.name().len(), String::new());
        }
        let display = self.display_name(show_extensions);
        let suffix = &self.name()[display.len()..];
        let selected = if self.is_dir || !suffix.is_empty() {
            display.len()
        } else {
            display
                .rfind('.')
                .filter(|&i| i > 0)
                .unwrap_or(display.len())
        };
        (display.into_owned(), selected, suffix.to_owned())
    }

    /// Returns the label for this entry using the current extension visibility.
    pub fn display_name(&self, show_file_extensions: bool) -> Cow<'_, str> {
        let shown = !self.suffix.never && (show_file_extensions || self.suffix.always);
        if self.is_dir || self.is_library() || shown {
            return Cow::Borrowed(self.name());
        }

        match self.name().rsplit_once('.') {
            // A leading dot by itself and an empty suffix are part of the name.
            Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => {
                Cow::Borrowed(stem)
            }
            _ => Cow::Borrowed(self.name()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Location {
    pub label: String,
    pub path: PathBuf,
    pub section: Section,
}

/// Where a row sits in Explorer's three-section navigation pane.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Section {
    /// Home and Gallery, above the first rule.
    Lead,
    /// A Quick Access row; `pinned` draws the thumbtack Explorer shows on its pins.
    QuickAccess { pinned: bool },
    /// A synced OneDrive root, which opens the tree section.
    Tree,
    /// A drive, which This PC owns.
    Drive,
}

/// The field identifier is shared by Details, sorting, grouping and the
/// stored folder options. The string form stays stable when adding fields.
macro_rules! fields {
    ($($(#[$attr:meta])* $field:ident => ($key:literal, $property:literal, $label:expr)),* $(,)?) => {
        #[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, PartialOrd, Ord)]
        pub enum SortColumn {
            $($(#[$attr])* $field,)*
            Property(u16),
        }

        impl SortColumn {
            pub const ALL: &[Self] = &[$(Self::$field),*];

            pub fn id(self) -> &'static str {
                match self {
                    $(Self::$field => $key,)*
                    Self::Property(index) => crate::shell::properties::column(index)
                        .map_or("", |column| &column.name),
                }
            }

            /// The Windows property this field shows.
            pub(crate) fn canonical(self) -> &'static str {
                match self {
                    $(Self::$field => $property,)*
                    Self::Property(_) => self.id(),
                }
            }

            /// The field for a Windows property.
            pub(crate) fn named(property: &str) -> Option<Self> {
                match property {
                    $($property => Some(Self::$field),)*
                    // Folders of the Shell's own, and the views kept for them, say these for
                    // the same columns.
                    "System.ItemType" => Some(Self::Kind),
                    "System.StorageProviderUIStatus" => Some(Self::Status),
                    other => Self::parse(other).filter(|field| matches!(field, Self::Property(_))),
                }
            }

            pub fn parse(s: &str) -> Option<Self> {
                match s {
                    $($key => Some(Self::$field),)*
                    _ if s.contains('.') => crate::shell::properties::find(s).map(Self::Property),
                    _ => None,
                }
            }

            pub fn label(self) -> &'static str {
                match self {
                    $(Self::$field => $label,)*
                    Self::Property(index) => crate::shell::properties::column(index)
                        .map_or("", |column| &column.label),
                }
            }
        }
    };
}

fields! {
    #[default]
    Name => ("name", "System.ItemNameDisplay", tr(Text::Name)),
    Modified => ("modified", "System.DateModified", tr(Text::DateModified)),
    Kind => ("kind", "System.ItemTypeText", tr(Text::Type)),
    Size => ("size", "System.Size", tr(Text::Size)),
    Status => ("status", "System.StorageProviderState", tr(Text::Status)),
    Created => ("created", "System.DateCreated", tr(Text::DateCreated)),
    Authors => ("authors", "System.Author", tr(Text::Authors)),
    Tags => ("tags", "System.Keywords", tr(Text::Tags)),
    Title => ("title", "System.Title", tr(Text::Title)),
    Extension => ("extension", "System.FileExtension", tr(Text::FileExtension)),
    Folder => ("folder", "System.ItemFolderPathDisplayNarrow", tr(Text::Folder)),
    Dimensions => ("dimensions", "System.Image.Dimensions", tr(Text::Dimensions)),
    Accessed => ("accessed", "System.DateAccessed", tr(Text::DateAccessed)),
    Attributes => ("attributes", "System.FileAttributes", tr(Text::Attributes)),
}

/// The folder an item is in as the Folder column names it: the name first, then where it is.
pub(crate) fn folder_label(path: &Path) -> Option<String> {
    let folder = path.parent()?;
    let Some(name) = folder.file_name() else {
        return Some(folder.to_string_lossy().into_owned());
    };
    let place = folder.parent()?.to_string_lossy();
    Some(format!(
        "{} ({})",
        name.to_string_lossy(),
        place.trim_end_matches('\\')
    ))
}

impl SortColumn {
    /// Which of a library's folders something is in.
    pub(crate) fn is_location(self) -> bool {
        self.property()
            .is_some_and(|property| property.name == crate::shell::properties::LOCATION)
    }

    /// The field for one of the details a folder offers. There, a file's type has two names, and
    /// Status and what its picture says in words are two.
    pub(crate) fn detail(property: &str) -> Option<Self> {
        match property {
            "System.ItemType" | crate::shell::properties::AVAILABILITY => Self::parse(property),
            other => Self::named(other),
        }
    }

    pub(crate) fn property(self) -> Option<&'static crate::shell::properties::Column> {
        let Self::Property(index) = self else {
            return None;
        };
        crate::shell::properties::column(index)
    }
    pub fn starts_descending(self) -> bool {
        self.property().map_or_else(
            || {
                matches!(
                    self,
                    Self::Modified | Self::Size | Self::Created | Self::Accessed
                )
            },
            |column| column.descending,
        )
    }
    pub(crate) fn right_aligned(self) -> bool {
        self == Self::Size || self.property().is_some_and(|column| column.right)
    }
    pub(crate) fn is_text(self) -> bool {
        self != Self::Size
            && !self.is_date()
            && self
                .property()
                .is_none_or(|column| column.data_type == crate::shell::properties::DataType::Text)
    }
    pub(crate) fn is_date(self) -> bool {
        matches!(self, Self::Modified | Self::Created | Self::Accessed)
            || self
                .property()
                .is_some_and(|column| column.data_type == crate::shell::properties::DataType::Date)
    }
    pub fn deferred(self) -> bool {
        matches!(
            self,
            Self::Created
                | Self::Accessed
                | Self::Authors
                | Self::Tags
                | Self::Title
                | Self::Dimensions
                | Self::Attributes
                | Self::Property(_)
        )
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SortSpec {
    pub column: SortColumn,
    pub descending: bool,
}

/// Explorer's own "Hidden items" switch, which the app matches at startup so a fresh
/// window shows what a File Explorer window of the same folder would.
pub(crate) fn explorer_shows_hidden() -> bool {
    explorer_flag("Hidden")
}

/// Whether Explorer shows protected operating system files: items marked both hidden and
/// system, such as a drive's $RECYCLE.BIN. Explorer keeps them out of sight even while hidden
/// items are shown, until "Hide protected operating system files" is turned off.
fn explorer_shows_protected() -> bool {
    explorer_flag("ShowSuperHidden")
}

/// Follow the user's tree preference without changing it.
pub(crate) fn expand_to_current_folder() -> bool {
    explorer_flag("NavPaneExpandToCurrentFolder")
}

/// One of Explorer's Folder Options switches, read where Explorer keeps it.
pub(crate) fn explorer_flag(flag: &str) -> bool {
    explorer_switch(flag, false)
}

pub(crate) fn explorer_switch(flag: &str, default: bool) -> bool {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced")
        .and_then(|key| key.get_value::<u32, _>(flag))
        .map_or(default, |value| value == 1)
}

/// A single level of the folder tree. Defer reading its descendants until
/// their disclosure indicators are on screen.
pub(crate) struct Subfolder {
    pub name: String,
    pub path: PathBuf,
    pub hidden: bool,
}

fn library_children(path: &Path) -> Vec<Subfolder> {
    let mut children = std::fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| sources::library_file(path))
        .map(|path| {
            let name = shell_name(&path).unwrap_or_else(|| {
                path.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
            Subfolder {
                name,
                path,
                hidden: false,
            }
        })
        .collect::<Vec<_>>();
    children.sort_by_cached_key(|item| item.name.to_lowercase());
    children
}

/// What the address bar lists below a folder: the folders in it, and after them the archives
/// Windows can show as folders, without their extensions and whatever program opens them. Hidden
/// ones are left out even where the folder itself shows them.
pub(crate) fn folder_names(path: &Path) -> Vec<(String, PathBuf)> {
    let visibility = Visibility::new(false);
    let mut archives: Vec<_> = fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|item| {
            item.metadata()
                .is_ok_and(|file| file.is_file() && visibility.shows(&file))
        })
        .map(|item| item.path())
        .filter(|path| sources::shown_as_folder(path))
        .filter_map(|path| Some((path.file_stem()?.to_string_lossy().into_owned(), path)))
        .collect();
    archives.sort_by_cached_key(|(name, _)| NaturalName::new(name));
    tree_children(path, false)
        .into_iter()
        .map(|folder| (folder.name, folder.path))
        .chain(archives)
        .collect()
}

pub(crate) fn tree_children(path: &Path, show_hidden: bool) -> Vec<Subfolder> {
    if !path.is_absolute() {
        return Vec::new();
    }
    if sources::libraries_root() == Some(path) {
        return library_children(path);
    }
    let visibility = Visibility::new(show_hidden);
    let Ok(directory) = exact_directory_path(path).and_then(|path| fs::read_dir(path.as_ref()))
    else {
        return match Source::from_file(path) {
            Ok(Some(Source::Library(library))) => library
                .roots
                .iter()
                .map(|path| Subfolder {
                    name: shell_name(path).unwrap_or_else(|| path.display().to_string()),
                    path: path.clone(),
                    hidden: false,
                })
                .collect(),
            Ok(Some(source @ Source::Archive(_))) => {
                let mut entries = source
                    .children(path, visibility, &AtomicBool::new(false))
                    .unwrap_or_default();
                entries.retain(|entry| entry.is_dir);
                sort_entries(&mut entries, SortSpec::default(), &AtomicBool::new(false));
                entries
                    .into_iter()
                    .map(|entry| Subfolder {
                        name: entry.name().to_owned(),
                        path: entry.path.clone(),
                        hidden: false,
                    })
                    .collect()
            }
            _ => Vec::new(),
        };
    };
    let mut folders = directory
        .flatten()
        .filter_map(|item| {
            let metadata = item.metadata().ok()?;
            let flags = metadata.file_attributes();
            if flags & FILE_ATTRIBUTE_DIRECTORY.0 == 0 || !visibility.shows(&metadata) {
                return None;
            }
            let file = item.file_name();
            let name = file.to_string_lossy().into_owned();
            Some((
                NaturalName::new(&name),
                Subfolder {
                    name,
                    path: path.join(file),
                    hidden: flags & FILE_ATTRIBUTE_HIDDEN.0 != 0,
                },
            ))
        })
        .collect::<Vec<_>>();
    folders.sort_by(|left, right| left.0.cmp(&right.0));
    folders.into_iter().map(|(_, item)| item).collect()
}

pub(crate) fn holds_folders(path: &Path, visibility: Visibility) -> bool {
    let Ok(directory) = exact_directory_path(path).and_then(|path| fs::read_dir(path.as_ref()))
    else {
        return false;
    };
    directory.flatten().any(|item| {
        item.metadata().is_ok_and(|metadata| {
            metadata.file_attributes() & FILE_ATTRIBUTE_DIRECTORY.0 != 0
                && visibility.shows(&metadata)
        })
    })
}

/// Grouped listings have no guaranteed global order, even when each
/// group is sorted. Rows remain available for individual reuse.
pub(crate) struct Previous {
    pub entries: Arc<Vec<Entry>>,
    pub order: Option<SortSpec>,
}

impl Previous {
    fn preserves_order(&self, sort: SortSpec) -> bool {
        // Additional shell properties can change without a file write.
        self.order == Some(sort)
            && matches!(
                sort.column,
                SortColumn::Name | SortColumn::Size | SortColumn::Modified | SortColumn::Kind
            )
    }
}

pub(crate) type ProviderFolder = Arc<crate::shell::items::Parent>;

pub(crate) struct Directory {
    pub entries: Vec<Entry>,
    pub source: Source,
    pub provider: Option<ProviderFolder>,
    /// The columns of a folder that names its own.
    pub fields: Fields,
}

struct Scan {
    entries: Vec<Entry>,
    provider: Option<ProviderFolder>,
    keys: Option<order::Keys>,
    ordered: bool,
}

impl Scan {
    fn unsorted(entries: Vec<Entry>) -> Self {
        Self {
            entries,
            provider: None,
            keys: None,
            ordered: false,
        }
    }

    fn sorted(mut self, sort: SortSpec, cancel: &AtomicBool) -> Vec<Entry> {
        if !self.ordered {
            order::sort_prepared(&mut self.entries, sort, cancel, self.keys);
        }
        self.entries
    }
}

#[cfg(any(test, feature = "comparison"))]
pub(crate) fn read_folder(
    path: &Path,
    sort: SortSpec,
    cancel: &AtomicBool,
    show_hidden: bool,
    prior: Option<&Previous>,
) -> io::Result<(Vec<Entry>, Source)> {
    read_folder_with(path, sort, cancel, show_hidden, prior, |_| {})
        .map(|listing| (listing.entries, listing.source))
}

/// Start independent work on the first local names while the Shell resolves
/// their type descriptions. The sorted listing remains the only source of rows.
pub(crate) fn read_folder_with(
    path: &Path,
    sort: SortSpec,
    cancel: &AtomicBool,
    show_hidden: bool,
    prior: Option<&Previous>,
    observe: impl FnOnce(&mut dyn Iterator<Item = &[u16]>),
) -> io::Result<Directory> {
    check_cancel(cancel)?;
    let visibility = Visibility::new(show_hidden);
    if path == Path::new(DESKTOP_PLACE) {
        let source = Source::desktop();
        let (mut entries, fields) = source.contents(path, visibility, cancel)?;
        // CompareIDs already gave us the exact namespace order. Ordinary
        // alphabetical sorting would interleave Home, Gallery and files.
        if sort.column == SortColumn::Name {
            if sort.descending {
                entries.reverse();
            }
        } else {
            sort_entries(&mut entries, sort, cancel);
        }
        check_cancel(cancel)?;
        return Ok(Directory {
            entries,
            source,
            provider: None,
            fields,
        });
    }
    let path = exact_directory_path(path)?;
    if sources::libraries_root().is_some_and(|root| paths::same_path(root, &path)) {
        let source = Source::Libraries;
        let (mut entries, fields) = source.contents(&path, visibility, cancel)?;
        sort_entries(&mut entries, sort, cancel);
        check_cancel(cancel)?;
        return Ok(Directory {
            entries,
            source,
            provider: None,
            fields,
        });
    }
    let mut fields = Fields::default();
    let (scan, source) = match disk_entries(&path, visibility, cancel, Some(sort), prior, observe) {
        Ok(items) => (items, Source::Disk),
        Err(error) => {
            check_cancel(cancel)?;
            let Some(source) = Source::from_file(&path)? else {
                return Err(error);
            };
            let (entries, own) = source.contents(&path, visibility, cancel)?;
            fields = own;
            (Scan::unsorted(entries), source)
        }
    };
    let provider = scan.provider.clone();
    let entries = scan.sorted(sort, cancel);
    check_cancel(cancel)?;
    types::listed();
    Ok(Directory {
        entries,
        source,
        provider,
        fields,
    })
}

fn disk_entries(
    path: &Path,
    visibility: Visibility,
    cancel: &AtomicBool,
    sort: Option<SortSpec>,
    prior: Option<&Previous>,
    observe: impl FnOnce(&mut dyn Iterator<Item = &[u16]>),
) -> io::Result<Scan> {
    check_cancel(cancel)?;
    if let Some(items) = directory::local_entries(path, visibility, cancel, sort, prior, observe) {
        return items;
    }
    let directory = fs::read_dir(path)?;
    check_cancel(cancel)?;
    let (provider, folder) = provider_folder(path);
    let mut entries = Vec::new();
    for item in directory {
        check_cancel(cancel)?;
        let item = item?;
        let metadata = item.metadata()?;
        if visibility.shows(&metadata) {
            entries.push(entry_from_dir_entry(&item, &metadata, provider));
        }
    }
    check_cancel(cancel)?;
    Ok(Scan {
        provider: folder,
        ..Scan::unsorted(entries)
    })
}

/// Preserves DOS paths that Win32 could otherwise resolve to a different name.
pub(crate) fn exact_path(path: &Path) -> Cow<'_, Path> {
    if !path.is_absolute() || !needs_verbatim_path(path) {
        return Cow::Borrowed(path);
    }
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Cow::Borrowed(path);
    };
    let mut verbatim = OsString::from(r"\\?\");
    match prefix.kind() {
        Prefix::Disk(_) => verbatim.push(prefix.as_os_str()),
        Prefix::UNC(server, share) => {
            verbatim.push(r"UNC\");
            verbatim.push(server);
            verbatim.push(r"\");
            verbatim.push(share);
        }
        _ => return Cow::Borrowed(path),
    }
    verbatim.push(r"\");

    // Resolve DOS dot components before switching to verbatim syntax, where they are literal.
    let mut names = Vec::new();
    for component in components {
        match component {
            Component::Normal(name) => names.push(name),
            Component::ParentDir => {
                names.pop();
            }
            _ => {}
        }
    }
    for (index, name) in names.into_iter().enumerate() {
        if index != 0 {
            verbatim.push(r"\");
        }
        verbatim.push(name);
    }
    Cow::Owned(PathBuf::from(verbatim))
}

fn needs_verbatim_path(path: &Path) -> bool {
    path.components().any(|component| {
        matches!(component, Component::Normal(name)
            if matches!(name.as_encoded_bytes().last(), Some(b'.' | b' ')))
    })
}

pub(crate) fn exact_directory_path(path: &Path) -> io::Result<Cow<'_, Path>> {
    let verbatim = matches!(path.components().next(), Some(Component::Prefix(prefix)) if prefix.kind().is_verbatim());
    let path = if path.is_absolute()
        && !verbatim
        && path.components().any(|part| part == Component::ParentDir)
    {
        // The Shell would find nothing by a path that goes back on itself.
        Cow::Owned(exact_path(&normalize_parents(path.to_path_buf())).into_owned())
    } else if path.is_absolute() {
        exact_path(path)
    } else {
        let mut components = path.components();
        let absolute = match components.next() {
            Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)) => {
                let base = path::absolute(Path::new(prefix.as_os_str()))?;
                join_address(&base, components.as_path())
            }
            Some(Component::Prefix(_)) | None => path::absolute(path)?,
            _ if looks_like_unc(path.as_os_str().as_encoded_bytes()) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    windows_error(ERROR_BAD_NETPATH, "Incomplete UNC path"),
                ));
            }
            _ => join_address(&std::env::current_dir()?, path),
        };
        Cow::Owned(exact_path(&absolute).into_owned())
    };
    if needs_verbatim_path(&path)
        && !matches!(path.components().next(), Some(Component::Prefix(prefix)) if prefix.kind().is_verbatim())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            windows_error(
                ERROR_NO_UNICODE_TRANSLATION,
                "Cannot preserve the Windows directory name exactly",
            ),
        ));
    }
    Ok(path)
}

fn looks_like_unc(bytes: &[u8]) -> bool {
    matches!(bytes, [b'\\' | b'/', b'\\' | b'/', ..])
}

fn check_cancel(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(AtomicOrdering::Relaxed) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            windows_error(ERROR_CANCELLED, "Directory listing canceled"),
        ))
    } else {
        Ok(())
    }
}

/// Which items a listing leaves out, as Explorer's Folder Options have it: hidden and system
/// items unless hidden items are shown, and protected operating system files (hidden and
/// system both) unless those are shown as well.
#[derive(Clone, Copy)]
pub(crate) struct Visibility {
    show_hidden: bool,
    show_protected: bool,
}

impl Visibility {
    pub(crate) fn new(show_hidden: bool) -> Self {
        Self {
            show_hidden,
            show_protected: explorer_shows_protected(),
        }
    }

    pub(crate) fn shows(self, metadata: &fs::Metadata) -> bool {
        self.shows_attributes(metadata.file_attributes())
    }

    pub(crate) fn shows_attributes(self, attributes: u32) -> bool {
        let protected = (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM).0;
        (self.show_hidden || attributes & protected == 0)
            && (self.show_protected || attributes & protected != protected)
    }
}

pub(crate) fn entry_from_dir_entry(
    item: &fs::DirEntry,
    metadata: &fs::Metadata,
    provider: bool,
) -> Entry {
    Record::from_disk(
        item.path(),
        metadata.file_size(),
        metadata.last_write_time(),
        metadata.creation_time(),
        metadata.last_access_time(),
        metadata.file_attributes(),
        provider,
    )
}

/// What a sync provider says of one item, or None when no provider answers for it.
pub(crate) fn provider_state(path: &Path) -> Option<u32> {
    with_provider(path, |state, _| state)
}

fn provider_folder(path: &Path) -> (bool, Option<ProviderFolder>) {
    if !crate::shell::content::synced(path) {
        return (false, None);
    }
    with_provider(path, |state, item| {
        let folder = (state != 0)
            .then(|| crate::shell::items::Parent::capture(path, item))
            .flatten();
        (state != 0, folder.map(Arc::new))
    })
    .unwrap_or_default()
}

fn with_provider<T>(
    path: &Path,
    read: impl FnOnce(u32, &windows::Win32::UI::Shell::IShellItem2) -> T,
) -> Option<T> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromParsingName};
    let _apartment = crate::shell::Apartment::initialize().ok()?;
    let key = (*crate::shell::properties::PROVIDER)?;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let item: IShellItem2 =
        unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }.ok()?;
    let state = unsafe { item.GetUInt32(&key) }.ok()?;
    Some(read(state, &item))
}

/// One Shell binding per parent, even across a viewport of many children.
/// Keep COM objects on the reading thread. The caller chooses when to
/// publish the answers, so a paint cannot see the worker halfway down a page.
pub(crate) fn read_status<'a>(
    entries: impl IntoIterator<Item = &'a Entry>,
    cancel: &AtomicBool,
    parent: Option<&crate::shell::items::Parent>,
    mut accept: impl FnMut(&'a Entry, u32),
) {
    use windows::{Win32::UI::Shell::IShellItem2, core::Interface};
    let mut pending = entries.into_iter().filter(|e| e.sync_pending()).peekable();
    if cancel.load(AtomicOrdering::Relaxed) || pending.peek().is_none() {
        return;
    }
    let apartment = crate::shell::Apartment::initialize().ok();
    let key = apartment
        .as_ref()
        .and_then(|_| *crate::shell::properties::PROVIDER);
    let siblings = crate::shell::items::Siblings::with_parent(key.as_ref().and(parent));
    for entry in pending {
        if cancel.load(AtomicOrdering::Relaxed) {
            break;
        }
        let state = key.and_then(|key| {
            let item = siblings.item(&entry.path)?.cast::<IShellItem2>().ok()?;
            unsafe { item.GetUInt32(&key) }.ok()
        });
        accept(entry, state.unwrap_or(0));
    }
}

/// Sorting and grouping need all the keys before they can order a listing.
pub(crate) fn resolve_status<'a>(
    entries: impl IntoIterator<Item = &'a Entry>,
    cancel: &AtomicBool,
) {
    // A sort or a filter can borrow the live rows. Stage the Shell work
    // here too, so cancellation can't leave a partly updated column.
    let mut values = Vec::new();
    read_status(entries, cancel, None, |entry, state| {
        values.push((entry, state))
    });
    if !cancel.load(AtomicOrdering::Relaxed) {
        for (entry, state) in values {
            entry.set_sync_state(state);
        }
    }
}

mod order;
pub(crate) use order::{sort_entries, sort_results, sort_text};

#[derive(Clone)]
pub(crate) struct NaturalName(Vec<u16>);

impl NaturalName {
    pub(crate) fn new(value: &str) -> Self {
        Self(value.encode_utf16().collect())
    }
}

impl Ord for NaturalName {
    fn cmp(&self, other: &Self) -> Ordering {
        self.cmp_in(other, crate::locale::sorting())
    }
}

impl NaturalName {
    /// The order of names in `region`, as Windows' own StrCmpLogicalW has it for the user's.
    fn cmp_in(&self, other: &Self, region: &windows::core::HSTRING) -> Ordering {
        if self.0.is_empty() || other.0.is_empty() {
            return self.0.len().cmp(&other.0.len());
        }
        // Both strings are valid UTF-16 and bounded by Windows filename and extension lengths.
        match unsafe {
            CompareStringEx(
                region,
                NORM_IGNORECASE | SORT_DIGITSASNUMBERS,
                &self.0,
                &other.0,
                None,
                None,
                None,
            )
        } {
            CSTR_LESS_THAN => Ordering::Less,
            CSTR_EQUAL => Ordering::Equal,
            CSTR_GREATER_THAN => Ordering::Greater,
            _ => self.0.cmp(&other.0),
        }
    }
}

impl PartialOrd for NaturalName {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for NaturalName {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for NaturalName {}

/// These two namespaces and the system drive mask are immediately
/// available even before Quick access returns on the first launch.
fn leading_locations() -> Vec<Location> {
    [
        (tr(Text::Home), HOME_PLACE),
        (tr(Text::Gallery), GALLERY_PLACE),
    ]
    .into_iter()
    .map(|(label, place)| Location {
        label: label.to_owned(),
        path: PathBuf::from(place),
        section: Section::Lead,
    })
    .collect()
}

pub(crate) fn initial_locations() -> Vec<Location> {
    let mut locations = leading_locations();
    append_drives(&mut locations);
    locations
}

/// The pane can provide standard locations if Windows has no Quick access
/// rows. Never insert these fallback locations in the shared Shell result.
pub(crate) fn locations(quick: &crate::shell::home::QuickAccess) -> Vec<Location> {
    let mut locations = leading_locations();
    let mut pins = quick
        .read()
        .iter()
        .map(|pin| Location {
            label: pin.label.clone(),
            path: pin.path.clone(),
            section: Section::QuickAccess { pinned: pin.pinned },
        })
        .collect::<Vec<_>>();
    if pins.is_empty() {
        pins = [
            (tr(Text::Downloads), FOLDERID_Downloads),
            (tr(Text::Desktop), FOLDERID_Desktop),
            (tr(Text::Documents), FOLDERID_Documents),
            (tr(Text::Pictures), FOLDERID_Pictures),
            (tr(Text::Music), FOLDERID_Music),
            (tr(Text::Videos), FOLDERID_Videos),
        ]
        .into_iter()
        .filter_map(|(label, id)| {
            // A namespace that resolves to no browsable directory is left out entirely, as
            // Explorer omits a location the Shell does not offer.
            known_folder(&id)
                .filter(|path| path.is_dir())
                .map(|path| Location {
                    label: label.to_owned(),
                    path,
                    section: Section::QuickAccess { pinned: true },
                })
        })
        .collect();
    }
    locations.extend(pins);
    // Explorer's tree section opens with the synced OneDrive roots.
    locations.extend(one_drive_roots().into_iter().map(|path| {
        // The sync provider registers a shorter name with the Shell than the directory has,
        // and Explorer shows that one.
        let label = shell_name(&path).unwrap_or_else(|| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        Location {
            label,
            path,
            section: Section::Tree,
        }
    }));

    append_drives(&mut locations);
    locations
}

/// The roots of all drives, removable and network ones too, without asking whether they are there.
pub(crate) fn drives() -> Vec<PathBuf> {
    let drives = unsafe { GetLogicalDrives() };
    (0..26)
        .filter(|index| drives & (1 << index) != 0)
        .map(|index| PathBuf::from(format!("{}:\\", char::from(b'A' + index))))
        .collect()
}

fn append_drives(locations: &mut Vec<Location>) {
    for path in drives() {
        locations.push(Location {
            label: path.to_string_lossy().trim_end_matches('\\').to_owned(),
            path,
            section: Section::Drive,
        });
    }
}

/// True when the Windows Subsystem for Linux is installed, which is when Explorer shows
/// its Linux node under the tree. The answer cannot change while the app runs.
pub(crate) fn linux_available() -> bool {
    use std::sync::OnceLock;

    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let mut path = PathBuf::from(
            std::env::var_os("SystemRoot").unwrap_or_else(|| OsString::from("C:\\Windows")),
        );
        path.push("System32");
        path.push("wsl.exe");
        path.is_file()
    })
}

/// The name Explorer shows for a folder, which a sync provider can register as something
/// shorter than the directory's own name.
pub(crate) fn shell_name(path: &Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY};

    let _apartment = crate::shell::Apartment::initialize().ok()?;
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    let item: IShellItem =
        unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }.ok()?;
    let text = unsafe { item.GetDisplayName(SIGDN_NORMALDISPLAY) }.ok()?;
    let name = unsafe { text.to_string() }
        .ok()
        .filter(|name| !name.is_empty());
    unsafe { CoTaskMemFree(Some(text.0.cast())) };
    name
}

/// The synced OneDrive roots, which Explorer lists at the head of its tree section. A sync
/// root is named "OneDrive" or "OneDrive - <organisation>" and sits at a drive root, not in
/// the profile.
fn one_drive_roots() -> Vec<PathBuf> {
    if crate::shell::capture::made_up() {
        return Vec::new();
    }
    let mut roots = Vec::new();
    let drives = unsafe { GetLogicalDrives() };
    for index in 0..26 {
        if drives & (1 << index) == 0 {
            continue;
        }
        let letter = char::from(b'A' + index);
        let Ok(entries) = fs::read_dir(format!("{letter}:\\")) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_root = path.file_name().is_some_and(|name| {
                let name = name.to_string_lossy();
                name == "OneDrive" || name.starts_with("OneDrive - ")
            });
            if is_root && path.is_dir() {
                roots.push(path);
            }
        }
    }
    // Windows also registers roots inside the user profile and on custom paths.
    for name in ["OneDriveConsumer", "OneDriveCommercial", "OneDrive"] {
        if let Some(value) = std::env::var_os(name) {
            let path = PathBuf::from(value);
            if path.is_absolute() && path.is_dir() && !roots.iter().any(|p| p == &path) {
                roots.push(path);
            }
        }
    }
    roots.sort_by(|left, right| left.file_name().cmp(&right.file_name()));
    roots
}

// The projected wrapper discards the out pointer on error. The Shell contract requires
// freeing the pointer even when the HRESULT indicates failure.
#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetKnownFolderPath(
        id: *const GUID,
        flags: u32,
        token: HANDLE,
        path: *mut PWSTR,
    ) -> HRESULT;
}

pub(crate) fn known_folder(id: &GUID) -> Option<PathBuf> {
    let mut buffer = PWSTR::null();
    // Windows supplies a NUL-terminated buffer on success. Free it with its matching allocator.
    unsafe {
        let status = SHGetKnownFolderPath(
            id,
            KF_FLAG_DONT_VERIFY.0 as u32,
            HANDLE::default(),
            &mut buffer,
        );
        let path = if status.is_ok() && !buffer.is_null() {
            Some(PathBuf::from(OsString::from_wide(buffer.as_wide())))
        } else {
            None
        };
        CoTaskMemFree(Some(buffer.0.cast()));
        path
    }
}

/// Resolves Windows paths against the displayed directory without opening the filesystem.
/// A bare drive letter opens its root. A drive-relative path uses the displayed directory
/// on the same drive and the drive root otherwise.
pub fn resolve_address(input: &str, current: &Path) -> PathBuf {
    // An unchanged address can represent a directory whose UTF-16 name was lossy on display.
    if input == current.to_string_lossy() {
        return current.to_path_buf();
    }
    let trimmed = input.trim();
    let input = trimmed
        .strip_prefix('"')
        .and_then(|path| path.strip_suffix('"'))
        .unwrap_or(trimmed);
    if input.is_empty() {
        return current.to_path_buf();
    }

    let path = Path::new(input);
    if path.is_absolute() {
        let ordinary = matches!(
            path.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::UNC(_, _))
        );
        return if ordinary {
            exact_path(&normalize_parents(path.to_path_buf())).into_owned()
        } else {
            exact_path(path).into_owned()
        };
    }
    // Keep incomplete UNC addresses separate from paths on the current local drive.
    if looks_like_unc(input.as_bytes()) {
        return path.to_path_buf();
    }

    let mut components = path.components();
    if let Some(Component::Prefix(prefix)) = components.next() {
        if let Prefix::Disk(drive) = prefix.kind() {
            let tail = components.as_path();
            let same_drive = matches!(
                current.components().next(),
                Some(Component::Prefix(prefix))
                    if matches!(prefix.kind(), Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) if letter == drive)
            );
            if same_drive && !tail.as_os_str().is_empty() {
                return exact_path(&join_address(current, tail)).into_owned();
            }
            let root = PathBuf::from(format!("{}:\\", char::from(drive)));
            return exact_path(&join_address(&root, tail)).into_owned();
        }
        return path.to_path_buf();
    }

    exact_path(&join_address(current, path)).into_owned()
}

fn join_address(current: &Path, path: &Path) -> PathBuf {
    if path.as_os_str().is_empty() || path == Path::new(".") {
        return current.to_path_buf();
    }
    normalize_parents(current.join(path))
}

fn normalize_parents(path: PathBuf) -> PathBuf {
    if !path.components().any(|part| part == Component::ParentDir) {
        return path;
    }

    // Resolve parents lexically without following junctions or leaving a volume or share root.
    let mut resolved = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir if resolved.file_name().is_some() => {
                resolved.pop();
            }
            Component::ParentDir if resolved.has_root() => {}
            _ => resolved.push(part.as_os_str()),
        }
    }
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_type_is_what_follows_the_last_dot() {
        for (name, kind) in [
            ("notes.txt", "txt"),
            ("archive.tar.gz", "gz"),
            (".gitignore", "gitignore"),
            ("plain", ""),
            ("ends.", ""),
            ("Chapter 1. The start", ""),
            (". hidden", ""),
        ] {
            let path = Path::new(r"C:\folder.with dots").join(name);
            assert_eq!(extension(&path), OsStr::new(kind), "{name}");
        }
    }

    #[test]
    fn a_folder_is_opened_by_the_path_it_really_has() {
        let open = |path: &str| exact_directory_path(Path::new(path)).unwrap().into_owned();
        assert_eq!(open(r"C:\one\..\two\."), PathBuf::from(r"C:\two"));
        assert_eq!(open(r"C:\one\two"), PathBuf::from(r"C:\one\two"));
    }

    /// Optional local benchmark. It only enumerates the supplied directory.
    /// Use --release, --ignored and --nocapture for comparable readings.
    #[test]
    #[ignore = "set RSEXPLORER_MEASURE_FOLDER to a disposable benchmark directory"]
    fn measure_live_listing() {
        let Some(path) = std::env::var_os("RSEXPLORER_MEASURE_FOLDER").map(PathBuf::from) else {
            return;
        };
        let cancel = AtomicBool::new(false);
        let (base, _) = read_folder(&path, SortSpec::default(), &cancel, false, None).unwrap();
        let base = Previous {
            entries: Arc::new(base),
            order: Some(SortSpec::default()),
        };
        for iteration in 0..4 {
            let start = std::time::Instant::now();
            let (fresh, _) =
                read_folder(&path, SortSpec::default(), &cancel, false, Some(&base)).unwrap();
            let elapsed = start.elapsed();
            let shared = fresh
                .iter()
                .zip(base.entries.iter())
                .filter(|(a, b)| Arc::ptr_eq(a, b))
                .count();
            eprintln!(
                "pass {iteration} live {:?} shared {shared} of {}",
                elapsed,
                base.entries.len()
            );
        }
    }

    #[test]
    #[ignore = "set RSEXPLORER_MEASURE_FOLDER to a disposable benchmark directory"]
    fn measure_directory() {
        let Some(path) = std::env::var_os("RSEXPLORER_MEASURE_FOLDER").map(PathBuf::from) else {
            return;
        };
        let cancel = AtomicBool::new(false);
        let visibility = Visibility::new(false);
        for iteration in 0..4 {
            let start = std::time::Instant::now();
            let scan = disk_entries(
                &path,
                visibility,
                &cancel,
                Some(SortSpec::default()),
                None,
                |_| {},
            )
            .unwrap();
            let read = start.elapsed();
            let items = scan.sorted(SortSpec::default(), &cancel);
            let name = start.elapsed();
            let mut sorted = std::hint::black_box(items.clone());
            let copied = start.elapsed();
            sort_entries(
                &mut sorted,
                SortSpec {
                    column: SortColumn::Modified,
                    descending: true,
                },
                &cancel,
            );
            let modified = start.elapsed();
            sort_entries(&mut sorted, SortSpec::default(), &cancel);
            let resorted = start.elapsed();
            assert_eq!(items.len(), sorted.len());
            std::hint::black_box(&sorted);
            drop(sorted);
            drop(items);
            eprintln!(
                "pass {iteration} read+keys {read:.1?} order {:.1?} ready {name:.1?} clone {:.1?} modified {:.1?} resort {:.1?} drop {:.1?}",
                name - read,
                copied - name,
                modified - copied,
                resorted - modified,
                start.elapsed() - resorted
            );
        }
    }

    #[test]
    fn deferred_status_is_lazy_until_visible_or_sorted() {
        let cancel = AtomicBool::new(false);
        let mut rows = (0..8)
            .map(|i| {
                Entry::new(Record {
                    details: Default::default(),
                    path: std::env::temp_dir().join(format!("rsexplorer-missing-{i}")),
                    kind: Default::default(),
                    suffix: Default::default(),
                    size: None,
                    modified: None,
                    is_dir: false,
                    sync: Some(Default::default()),
                })
            })
            .collect::<Vec<_>>();
        sort_entries(&mut rows, SortSpec::default(), &cancel);
        assert!(rows.iter().all(|e| e.sync_pending()));
        resolve_status(rows[1..3].iter(), &cancel);
        assert_eq!(rows.iter().filter(|r| r.sync_pending()).count(), 6);
        cancel.store(true, AtomicOrdering::Relaxed);
        resolve_status(rows.iter(), &cancel);
        assert_eq!(rows.iter().filter(|r| r.sync_pending()).count(), 6);
        cancel.store(false, AtomicOrdering::Relaxed);
        sort_entries(
            &mut rows,
            SortSpec {
                column: SortColumn::Status,
                descending: false,
            },
            &cancel,
        );
        assert!(rows.iter().all(|r| r.sync_state().is_some()));
    }

    fn rename(name: &str, dir: bool, extensions: bool) -> (String, usize, String) {
        Record::file(PathBuf::from(name), dir, None, None, false).rename_parts(extensions)
    }

    /// As File Explorer lists them, with extensions hidden and shown.
    #[test]
    fn hiding_extensions_leaves_those_windows_does_not_know() {
        let shown = |name: &str, extensions| {
            let file = Record::file(PathBuf::from(name), false, None, None, false);
            file.display_name(extensions).into_owned()
        };
        for (name, hidden, all) in [
            ("note.txt", "note", "note.txt"),
            ("a.b.txt", "a.b", "a.b.txt"),
            ("tool.dll", "tool.dll", "tool.dll"),
            ("driver.sys", "driver.sys", "driver.sys"),
            ("x.unheard-of", "x.unheard-of", "x.unheard-of"),
            ("x.a b", "x.a b", "x.a b"),
            ("x.", "x.", "x."),
            (".gitignore", ".gitignore", ".gitignore"),
            ("site.url", "site", "site"),
            ("Music.library-ms", "Music", "Music"),
        ] {
            assert_eq!(shown(name, false), hidden);
            assert_eq!(shown(name, true), all);
        }
    }

    #[test]
    fn a_trail_lists_folders_and_then_archives_without_their_extensions() {
        let base = std::env::temp_dir().join(format!("rsexplorer-below-{}", std::process::id()));
        for folder in ["z", "a10", "a2"] {
            fs::create_dir_all(base.join(folder)).unwrap();
        }
        for file in ["b.zip", "a.ZIP", "note.txt"] {
            fs::write(base.join(file), b"x").unwrap();
        }
        let names: Vec<_> = folder_names(&base)
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        fs::remove_dir_all(&base).unwrap();
        assert_eq!(names, ["a2", "a10", "z", "a", "b"]);
    }

    #[test]
    fn rename_preserves_hidden_extensions_and_selects_dotted_folder_names() {
        assert_eq!(rename("1.2", true, true), ("1.2".into(), 3, String::new()));
        assert_eq!(
            rename("α.one.txt", false, true),
            ("α.one.txt".into(), 6, String::new())
        );
        assert_eq!(
            rename("α.one.txt", false, false),
            ("α.one".into(), 6, ".txt".into())
        );
        assert_eq!(
            rename("app.LNK", false, true),
            ("app".into(), 3, ".LNK".into())
        );
        assert_eq!(
            rename(".env", false, false),
            (".env".into(), 4, String::new())
        );
    }
}
