//! The list, its selection and its history work with entries regardless of
//! how Windows enumerates them. The origin travels with each listing, including
//! sorts and searches. A parsing name in a ZIP isn't a file on disk.
use super::{Entry, SortColumn, Visibility, check_cancel, known_folder, paths::same_path};
use crate::folder_views::FolderView;
use crate::locale::{Text, tr};
use crate::shell::windows_error;
use crate::shell::{
    self,
    archive::Format,
    columns::{self, Column},
    commands::Action,
    folder::{self, Child, DesktopItem},
};
use std::{
    ffi::{OsStr, OsString},
    fs, io,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::Win32::Foundation::{ERROR_NOT_SUPPORTED, ERROR_PATH_NOT_FOUND};
use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        Storage::FileSystem::GetLongPathNameW,
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            SystemServices::{SFGAO_FOLDER, SFGAO_STREAM},
        },
        UI::Shell::{
            ASSOCF_NONE, ASSOCSTR_PROGID, AssocQueryStringW, FOLDERID_Libraries, IShellFolder,
            IShellLibrary, SHCONTF_FOLDERS, SHCONTF_INCLUDEHIDDEN, SHCONTF_INCLUDESUPERHIDDEN,
            SHCONTF_NONFOLDERS, ShellLibrary,
        },
    },
    core::{GUID, HSTRING, PWSTR},
};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) enum Source {
    #[default]
    Disk,
    /// The folder that holds every library.
    Libraries,
    Library(Arc<Folders>),
    Desktop(Arc<Folders>),
    Archive(PathBuf),
}

/// A column as the folder being shown has it. Its word may not be the property's own: a
/// cabinet says Date for the date a file was modified.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OwnField {
    pub field: SortColumn,
    pub label: gpui::SharedString,
    pub characters: u16,
    pub right: bool,
    pub shown: bool,
}

/// Every column of a folder that names its own, in its order. Empty for a directory.
pub(crate) type Fields = Arc<[OwnField]>;

#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) struct Folders {
    pub(crate) roots: Vec<PathBuf>,
    save: Option<usize>,
    /// The folder type of a library, such as Documents.Library.
    kind: Option<String>,
    /// A library names more than one folder. They may be the same one, as Documents and
    /// OneDrive's Documents are, and then there are fewer roots.
    several: bool,
}

impl Folders {
    fn from_shell(library: &IShellLibrary) -> Result<Self, String> {
        let roots = folder::library_roots(library).map_err(|e| e.to_string())?;
        let save = folder::library_destination(library)
            .and_then(|target| roots.iter().position(|path| same_path(path, &target)));
        let kind = unsafe { library.GetFolderType() }
            .ok()
            .and_then(|id| shell::view_settings::type_name(&format!("{{{id:?}}}")))
            .map(|name| format!("{name}.Library"));
        Ok(Self {
            roots,
            save,
            kind,
            several: false,
        })
    }
}

pub(crate) fn library_file(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("library-ms"))
}

pub(crate) fn libraries_root() -> Option<&'static Path> {
    static ROOT: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| known_folder(&FOLDERID_Libraries))
        .as_deref()
}

pub(crate) fn in_libraries(path: &Path) -> bool {
    library_file(path)
        && path
            .parent()
            .zip(libraries_root())
            .is_some_and(|(parent, root)| same_path(parent, root))
}

const LIBRARIES: &str = "::{031E4825-7B94-4DC3-B131-E946B44C8DD5}";

/// What the Shell calls Libraries, or a library in it. File Explorer keeps their views by it.
pub(crate) fn library_name(path: &Path) -> Option<String> {
    if in_libraries(path) {
        return Some(format!(r"{LIBRARIES}\{}", path.file_name()?.to_str()?));
    }
    libraries_root()
        .is_some_and(|root| same_path(root, path))
        .then(|| LIBRARIES.to_owned())
}

/// Where the folder of libraries, or a library in it, is on the disk, by what the Shell calls it.
pub(crate) fn library_address(name: &str) -> Option<PathBuf> {
    let typed = name
        .get(..6)
        .is_some_and(|head| head.eq_ignore_ascii_case("shell:"));
    let name = if typed { &name[6..] } else { name };
    let (place, library) = name.split_once(['\\', '/']).unwrap_or((name, ""));
    if !(place.eq_ignore_ascii_case(LIBRARIES) || typed && place.eq_ignore_ascii_case("Libraries"))
    {
        return None;
    }
    let root = libraries_root()?;
    if library.is_empty() {
        return Some(root.to_owned());
    }
    Some(root.join(library)).filter(|path| registered_library(path))
}

/// Never discover library locations from arbitrary downloaded library files.
pub(crate) fn registered_library(path: &Path) -> bool {
    in_libraries(path) && fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
}

pub(crate) fn is_container(path: &Path) -> bool {
    library_file(path) || Action::handles_archive(path)
}

/// The archive a path is, or is somewhere inside of.
pub(crate) fn archive_root(path: &Path) -> Option<&Path> {
    path.ancestors()
        .find(|p| Action::handles_archive(p) && p.is_file())
}

/// Whether Windows can show a file as a folder.
pub(crate) fn shown_as_folder(path: &Path) -> bool {
    Action::handles_archive(path) || registered_library(path)
}

/// A user who has chosen another application for this archive type keeps it.
/// Typing its path or asking to browse it in a tab is always explicit.
pub(crate) fn opens_here(path: &Path) -> bool {
    if library_file(path) {
        return registered_library(path);
    }
    if !Action::handles_archive(path) {
        return false;
    }
    let Some(ext) = path.extension().and_then(OsStr::to_str) else {
        return false;
    };
    let association = HSTRING::from(format!(".{ext}"));
    let mut text = [0; 256];
    let mut length = text.len() as u32;
    let result = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_PROGID,
            &association,
            None,
            Some(PWSTR(text.as_mut_ptr())),
            &mut length,
        )
    };
    if result.is_err() || length <= 1 || length as usize > text.len() {
        return false;
    }
    let id = String::from_utf16_lossy(&text[..length as usize - 1]);
    ["CompressedFolder", "ArchiveFolder", "CABFolder"]
        .iter()
        .any(|kind| kind.eq_ignore_ascii_case(&id))
}

impl Source {
    /// Always try ReadDirectory first. "photos.zip" can also be a real folder.
    pub(super) fn from_file(path: &Path) -> io::Result<Option<Self>> {
        if registered_library(path) {
            return load_library(path)
                .map(|library| Some(Self::Library(library.into())))
                .map_err(io::Error::other);
        }
        let Some(root) = archive_root(path) else {
            return Ok(None);
        };
        shell::shell_path(path).map_err(io::Error::other)?;
        Ok(Some(Self::Archive(root.into())))
    }

    pub(super) fn desktop() -> Self {
        Self::Desktop(Folders::desktop().into())
    }

    pub(crate) fn archive(&self) -> Option<&Path> {
        match self {
            Self::Archive(root) => Some(root),
            _ => None,
        }
    }

    /// Never interpret a library description, an archive or its internal
    /// parsing names as a filesystem target. Windows chooses the save folder.
    pub(crate) fn destination<'a>(&'a self, directory: &'a Path) -> Option<&'a Path> {
        match self {
            Self::Disk | Self::Libraries => Some(directory),
            Self::Library(folders) | Self::Desktop(folders) => {
                folders.roots.get(folders.save?).map(PathBuf::as_path)
            }
            Self::Archive(_) => None,
        }
    }

    /// Ordinary disk entries share one provider. The desktop and a
    /// library may start with links or items from an unsynced root.
    pub(crate) fn has_status(&self, entries: &[Entry]) -> bool {
        if matches!(self, Self::Desktop(_) | Self::Library(_)) {
            entries.iter().any(|entry| entry.sync.is_some())
        } else {
            entries.first().is_some_and(|entry| entry.sync.is_some())
        }
    }

    /// The directories a search here goes through. Libraries has those of every library.
    pub(crate) fn search_roots(&self) -> Vec<PathBuf> {
        if !matches!(self, Self::Libraries) {
            return self.roots().to_vec();
        }
        let mut roots: Vec<PathBuf> = Vec::new();
        let files = libraries_root().and_then(|root| fs::read_dir(root).ok());
        for file in files.into_iter().flatten().flatten() {
            let Ok(library) = load_library(&file.path()) else {
                continue;
            };
            for root in library.roots {
                if !roots.iter().any(|known| same_path(known, &root)) {
                    roots.push(root);
                }
            }
        }
        roots
    }

    /// Whether there is more than one folder to tell apart by where it is.
    pub(crate) fn has_locations(&self) -> bool {
        matches!(self, Self::Library(folders) if folders.several)
    }

    pub(crate) fn roots(&self) -> &[PathBuf] {
        match self {
            Self::Library(folders) | Self::Desktop(folders) => &folders.roots,
            _ => &[],
        }
    }

    pub(crate) fn children(
        &self,
        path: &Path,
        visibility: Visibility,
        cancel: &AtomicBool,
    ) -> io::Result<Vec<Entry>> {
        Ok(self.contents(path, visibility, cancel)?.0)
    }

    pub(crate) fn contents(
        &self,
        path: &Path,
        visibility: Visibility,
        cancel: &AtomicBool,
    ) -> io::Result<(Vec<Entry>, Fields)> {
        Ok(match self {
            Self::Archive(archive) => return members(archive, path, visibility, cancel),
            Self::Libraries => (libraries(path, cancel)?, listed_fields(UNDER_LIBRARIES)),
            Self::Library(folders) => (
                self.files(path, visibility, cancel)?,
                listed_fields(folders.kind.as_deref().unwrap_or(ANY_LIBRARY)),
            ),
            Self::Desktop(_) => (self.files(path, visibility, cancel)?, desktop_fields()),
            Self::Disk => (self.files(path, visibility, cancel)?, Fields::default()),
        })
    }

    /// How a place opens when neither File Explorer nor anyone here has chosen, and the folder
    /// type that decides the rest.
    pub(crate) fn usual_view(&self) -> (FolderView, Option<&str>) {
        match self {
            Self::Archive(archive) if Format::of(archive).opens_as_tiles() => {
                (FolderView::Tiles, None)
            }
            Self::Desktop(_) => (FolderView::Tiles, None),
            Self::Libraries => (FolderView::Tiles, Some(UNDER_LIBRARIES)),
            Self::Library(folders) => (
                FolderView::Details,
                Some(folders.kind.as_deref().unwrap_or(ANY_LIBRARY)),
            ),
            Self::Disk | Self::Archive(_) => (FolderView::Details, None),
        }
    }

    fn files(
        &self,
        path: &Path,
        visibility: Visibility,
        cancel: &AtomicBool,
    ) -> io::Result<Vec<Entry>> {
        check_cancel(cancel)?;
        let mut entries = Vec::new();
        if let Self::Library(library) = self {
            let mut failed = None;
            let mut opened = false;
            for root in &library.roots {
                check_cancel(cancel)?;
                match super::disk_entries(root, visibility, cancel, None, None, |_| {}) {
                    Ok(scan) => {
                        opened = true;
                        entries.extend(scan.entries);
                    }
                    Err(error) => failed = Some(error),
                }
            }
            check_cancel(cancel)?;
            if !opened && let Some(error) = failed {
                return Err(error);
            }
            return Ok(entries);
        }
        let Self::Desktop(folders) = self else {
            return Err(io::Error::other(windows_error(
                ERROR_NOT_SUPPORTED,
                "A disk directory needs filesystem enumeration",
            )));
        };
        let synced = self
            .destination(path)
            .and_then(super::provider_state)
            .is_some_and(|state| state != 0);
        // A place is kept in sync if the folder it is in is. OneDrive itself is not.
        let mut owners = std::collections::HashMap::<PathBuf, bool>::new();
        let mut owned = |path: &Path| {
            path.parent().is_some_and(|parent| {
                *owners.entry(parent.to_owned()).or_insert_with(|| {
                    super::provider_state(parent).is_some_and(|state| state != 0)
                })
            })
        };
        for item in desktop_targets(contents_flags(visibility), cancel)? {
            check_cancel(cancel)?;
            let synced = synced && owned(&item.path);
            if let Some(entry) = folders.desktop_entry(item, visibility, synced) {
                entries.push(entry);
            }
        }
        Ok(entries)
    }
}

const UNDER_LIBRARIES: &str = "UsersLibraries";
const ANY_LIBRARY: &str = "Generic.Library";

fn libraries(path: &Path, cancel: &AtomicBool) -> io::Result<Vec<Entry>> {
    let _apartment = shell::Apartment::ole().map_err(io::Error::other)?;
    let mut entries = Vec::new();
    for file in fs::read_dir(path)? {
        check_cancel(cancel)?;
        let path = file?.path();
        if !registered_library(&path) {
            continue;
        }
        let name = super::shell_name(&path).or_else(|| path.file_stem()?.to_str().map(Into::into));
        let Some(name) = name else { continue };
        entries.push(Arc::new(super::Record {
            details: super::Details::Library(super::Place {
                name: name.into_boxed_str(),
                rights: shell::items::rights(&path),
            }),
            is_dir: false,
            size: None,
            modified: fs::metadata(&path).and_then(|meta| meta.modified()).ok(),
            kind: super::types::of(&path, false).name,
            suffix: Default::default(),
            sync: None,
            path,
        }));
    }
    Ok(entries)
}

/// The columns Windows lists for a folder type, in its order.
fn listed_fields(kind: &str) -> Fields {
    // What a folder of the Shell gives these, where the type does not say.
    let usual = |field: SortColumn| match field {
        SortColumn::Name | SortColumn::Title | SortColumn::Created => 20,
        SortColumn::Modified => 18,
        SortColumn::Kind => 15,
        SortColumn::Tags => 11,
        SortColumn::Size => 10,
        SortColumn::Authors => 9,
        field => field.property().map_or(15, |property| property.characters),
    };
    shell::view_settings::listed(kind)
        .into_iter()
        .filter_map(|(spec, shown)| {
            let field = SortColumn::named(&spec.name)?;
            Some(OwnField {
                field,
                label: field.label().into(),
                characters: spec.characters.unwrap_or_else(|| usual(field)),
                right: field.right_aligned(),
                shown,
            })
        })
        .collect()
}

fn desktop_fields() -> Fields {
    let Ok(_apartment) = shell::Apartment::ole() else {
        return Fields::default();
    };
    unsafe { windows::Win32::UI::Shell::SHGetDesktopFolder() }
        .map(|folder| own_fields(&own_columns(&folder)))
        .unwrap_or_default()
}

/// The columns a folder of the Shell has itself, and what they are here.
fn own_columns(folder: &IShellFolder) -> Vec<(SortColumn, Column)> {
    columns::offered(folder)
        .into_iter()
        .filter_map(|column| {
            // Where a cabinet keeps a file has no name of its own in Windows.
            let field = match &column.name {
                Some(name) => SortColumn::named(name)?,
                None => SortColumn::Folder,
            };
            Some((field, column))
        })
        .collect()
}

fn own_fields(columns: &[(SortColumn, Column)]) -> Fields {
    columns
        .iter()
        .map(|(field, column)| OwnField {
            field: *field,
            label: column.label.clone().into(),
            characters: column.characters,
            right: column.right,
            shown: column.shown,
        })
        .collect()
}

fn contents_flags(visibility: Visibility) -> i32 {
    let mut flags = SHCONTF_FOLDERS.0 | SHCONTF_NONFOLDERS.0;
    if visibility.show_hidden {
        flags |= SHCONTF_INCLUDEHIDDEN.0;
    }
    if visibility.show_protected {
        flags |= SHCONTF_INCLUDESUPERHIDDEN.0;
    }
    flags
}

/// The folders of an archive are the Shell's own, one for each kind, and say themselves what
/// their columns are.
fn members(
    archive: &Path,
    directory: &Path,
    visibility: Visibility,
    cancel: &AtomicBool,
) -> io::Result<(Vec<Entry>, Fields)> {
    const TITLE: &str = "the compressed folder";
    check_cancel(cancel)?;
    let _apartment = shell::Apartment::ole().map_err(io::Error::other)?;
    let folder = folder::bind(directory.as_os_str(), TITLE).map_err(io::Error::other)?;
    let columns = own_columns(&folder);
    let fields = own_fields(&columns);
    let extra: Vec<_> = columns
        .into_iter()
        .filter(|(field, _)| matches!(field, SortColumn::Property(_)))
        .collect();
    let named = long_name(archive);
    let archive = Arc::<Path>::from(archive);
    let mut entries = Vec::new();
    folder::enumerate_children(&folder, TITLE, contents_flags(visibility), |folder, id| {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        let child = Child { folder, pidl: id.0 };
        let found = member(
            &archive,
            named.as_deref(),
            directory,
            &child,
            visibility,
            &extra,
        );
        if let Some(entry) = found {
            entries.push(entry);
        }
        true
    })
    .map_err(io::Error::other)?;
    check_cancel(cancel)?;
    Ok((entries, fields))
}

/// The name on disk of an archive that may have been opened by a short one, as programs get it for
/// the temporary folder: `C:\Users\LONGNA~1\AppData\…`.
fn long_name(archive: &Path) -> Option<PathBuf> {
    if !archive.as_os_str().as_encoded_bytes().contains(&b'~') {
        return None;
    }
    let mut long = vec![0; 32768];
    let length = unsafe { GetLongPathNameW(&HSTRING::from(archive), Some(&mut long)) } as usize;
    (1..long.len())
        .contains(&length)
        .then(|| OsString::from_wide(&long[..length]).into())
}

/// Windows says where a member is by the archive's name on disk. This says it by the name the
/// archive was opened by.
fn as_opened(archive: &Path, named: &Path, absolute: PathBuf) -> PathBuf {
    let mut parts = absolute.components();
    let head: PathBuf = parts.by_ref().take(named.components().count()).collect();
    if same_path(&head, named) {
        archive.join(parts.as_path())
    } else {
        absolute
    }
}

fn member(
    archive: &Arc<Path>,
    named: Option<&Path>,
    directory: &Path,
    child: &Child<'_>,
    visibility: Visibility,
    extra: &[(SortColumn, Column)],
) -> Option<Entry> {
    let item = child.item()?;
    let name = child.relative_name()?;
    let mut absolute = child.path()?;
    if let Some(named) = named {
        absolute = as_opened(archive, named, absolute);
    }
    // A cabinet has no folders to open. It lists every file, whichever folder that is in.
    let cabinet = Format::of(archive) == Format::Cabinet;
    let path = if cabinet {
        cabinet_file(archive, &absolute)?
    } else {
        archive_child(directory, &name, &absolute)?
    };
    let key = |pid| PROPERTYKEY {
        fmtid: GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac),
        pid,
    };
    let attrs = unsafe { item.GetUInt32(&key(13)) }.unwrap_or(0);
    if !visibility.shows_attributes(attrs) {
        return None;
    }
    let flags = unsafe { item.GetAttributes(SFGAO_FOLDER | SFGAO_STREAM) }.ok()?;
    let is_dir = flags.contains(SFGAO_FOLDER) && !flags.contains(SFGAO_STREAM);
    let size = if is_dir {
        None
    } else {
        unsafe { item.GetUInt64(&key(12)) }.ok()
    };
    let modified = unsafe { item.GetFileTime(&key(14)) }
        .ok()
        .and_then(folder::time);
    let mut cells: Vec<_> = extra
        .iter()
        .filter_map(|(field, column)| Some((*field, column.value(&item)?)))
        .collect();
    if cabinet
        && let Ok(inner) = path.strip_prefix(archive)
        && let Some(within) = inner.parent().and_then(Path::to_str)
        && !within.is_empty()
    {
        cells.push((
            SortColumn::Folder,
            columns::Value {
                text: format!(r"{within}\").into(),
                number: None,
            },
        ));
    }
    Some(super::Record::member(
        archive.clone(),
        path,
        is_dir,
        size,
        modified,
        cells,
    ))
}

/// The Shell desktop merges two physical directories and links to places
/// elsewhere in the namespace. Share resolution with the address dropdown.
pub(crate) fn desktop_folders(show_hidden: bool) -> Vec<(String, PathBuf)> {
    let mut flags = SHCONTF_FOLDERS.0;
    if show_hidden {
        flags |= SHCONTF_INCLUDEHIDDEN.0;
    }
    desktop_targets(flags, &AtomicBool::new(false))
        .unwrap_or_default()
        .into_iter()
        .map(|item| (item.name, item.path))
        .collect()
}

fn desktop_targets(flags: i32, cancel: &AtomicBool) -> io::Result<Vec<DesktopItem>> {
    let children = folder::desktop_items(flags, cancel).map_err(io::Error::other)?;
    check_cancel(cancel)?;
    Ok(children
        .into_iter()
        .filter_map(|item| {
            let path = if item.path.is_absolute() {
                item.path
            } else {
                let name = item.path.to_str()?;
                if name.eq_ignore_ascii_case(LIBRARIES) {
                    libraries_root()?.to_owned()
                } else if name.eq_ignore_ascii_case(super::CONTROL_PANEL) {
                    super::CONTROL_PANEL.into()
                } else {
                    super::namespace_path(name)?.into()
                }
            };
            Some(DesktopItem { path, ..item })
        })
        .collect())
}

impl Folders {
    fn desktop() -> Self {
        use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_PublicDesktop};
        let personal = known_folder(&FOLDERID_Desktop);
        // Never turn the public desktop into the save folder if a
        // redirected personal desktop can't be resolved.
        let save = personal.as_ref().map(|_| 0);
        let mut roots: Vec<_> = personal.into_iter().collect();
        if let Some(public) = known_folder(&FOLDERID_PublicDesktop)
            && !roots.iter().any(|p| same_path(p, &public))
        {
            roots.push(public);
        }
        Self {
            roots,
            save,
            ..Self::default()
        }
    }

    fn desktop_entry(
        &self,
        item: DesktopItem,
        visibility: Visibility,
        synced: bool,
    ) -> Option<Entry> {
        use std::os::windows::fs::MetadataExt;
        let DesktopItem { name, path, rights } = item;
        if !path
            .parent()
            .is_some_and(|p| self.roots.iter().any(|root| same_path(p, root)))
        {
            // A known folder on the desktop is a link. A delete, rename or
            // drag on it must never be redirected to the underlying folder.
            let sync = (synced && path.is_absolute()).then(std::sync::OnceLock::new);
            return Some(Arc::new(super::Record {
                path,
                details: super::Details::Place(super::Place {
                    name: name.into_boxed_str(),
                    rights,
                }),
                is_dir: true,
                size: None,
                modified: None,
                kind: tr(Text::SystemFolder).into(),
                suffix: Default::default(),
                sync,
            }));
        }
        let metadata = fs::symlink_metadata(&path).ok()?;
        if !visibility.shows(&metadata) {
            return None;
        }
        Some(super::Record::from_disk(
            path,
            metadata.file_size(),
            metadata.last_write_time(),
            metadata.creation_time(),
            metadata.last_access_time(),
            metadata.file_attributes(),
            synced,
        ))
    }
}

fn load_library(path: &Path) -> Result<Folders, String> {
    if !registered_library(path) {
        return Err(windows_error(
            ERROR_PATH_NOT_FOUND,
            "Windows does not recognize this library",
        ));
    }
    let _apartment = shell::Apartment::ole()?;
    let item = shell::shell_item(path)?;
    let library: IShellLibrary =
        unsafe { CoCreateInstance(&ShellLibrary, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| e.to_string())?;
    unsafe { library.LoadLibraryFromItem(&item, 0) }.map_err(|e| e.to_string())?;
    let mut folders = Folders::from_shell(&library)?;
    folders.several = fs::read_to_string(path).is_ok_and(|text| names_several(&text));
    Ok(folders)
}

/// Windows has no call for how many folders a library's description names.
fn names_several(description: &str) -> bool {
    let folders = description
        .split("<searchConnectorDescription")
        .skip(1)
        .filter(|rest| rest.starts_with([' ', '>', '\r', '\n', '\t']));
    folders.count() > 1
}

/// Validate both representations before making an archive entry navigable.
/// The in-folder name must be a single Win32 filename and the absolute name
/// must identify that exact child. Extraction stays with Windows.
fn archive_child(parent: &Path, name: &OsStr, absolute: &Path) -> Option<PathBuf> {
    if name.to_str().is_none() || !shell::shell_name_is_literal(name) {
        return None;
    }
    let path = parent.join(name);
    same_path(&path, absolute).then_some(path)
}

/// The same rule for the whole way down: every part is a plain file name, so that nothing in a
/// cabinet can lead out of it.
fn cabinet_file(cabinet: &Path, absolute: &Path) -> Option<PathBuf> {
    let inner = absolute.strip_prefix(cabinet).ok()?;
    let mut parts = inner.components().peekable();
    parts.peek()?;
    parts
        .all(|part| {
            matches!(part, std::path::Component::Normal(name)
                if name.to_str().is_some() && shell::shell_name_is_literal(name))
        })
        .then(|| cabinet.join(inner))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_library_can_name_one_folder_twice() {
        let folder = |url: &str| {
            format!(
                "<searchConnectorDescription publisher=\"x\"><url>{url}</url></searchConnectorDescription>"
            )
        };
        let library = |folders: &[&str]| {
            let folders: String = folders.iter().map(|url| folder(url)).collect();
            format!("<searchConnectorDescriptionList>{folders}</searchConnectorDescriptionList>")
        };
        assert!(names_several(&library(&[
            "knownfolder:{A}",
            "knownfolder:{B}"
        ])));
        assert!(!names_several(&library(&["knownfolder:{A}"])));
        assert!(!names_several(&library(&[])));
    }

    #[test]
    fn desktop_folder_links_do_not_become_mutable_file_targets() {
        let here = std::env::current_exe().unwrap();
        let root = here.parent().unwrap().to_owned();
        let public = root.join("other");
        let folders = Folders {
            roots: vec![root.clone(), public.clone()],
            save: Some(0),
            ..Default::default()
        };
        let visible = Visibility {
            show_hidden: true,
            show_protected: true,
        };
        let item = |name: &str, path| DesktopItem {
            name: name.into(),
            path,
            rights: Default::default(),
        };
        let file = folders
            .desktop_entry(item("ignored", here.clone()), visible, true)
            .unwrap();
        assert!(file.sync_pending());
        assert!(!file.is_place());
        assert!(!file.is_dir);
        assert_eq!(file.path, here);
        for path in [
            PathBuf::from(crate::listing::HOME_PLACE),
            root.clone(),
            public.join("child").join("link"),
        ] {
            let link = folders
                .desktop_entry(item("Display name", path.clone()), visible, true)
                .unwrap();
            assert_eq!(link.sync_pending(), path.is_absolute());
            assert!(link.is_place());
            assert!(link.is_dir);
            assert_eq!(link.name(), "Display name");
            assert_eq!(link.path, path);
        }
        let desktop = Source::Desktop(folders.into());
        let id = Path::new(crate::listing::DESKTOP_PLACE);
        assert_eq!(desktop.destination(id), Some(root.as_path()));
        let missing = Source::Desktop(
            Folders {
                roots: vec![public],
                ..Default::default()
            }
            .into(),
        );
        assert_eq!(missing.destination(id), None);
    }

    #[test]
    #[ignore = "enumerates the current user's shell desktop without opening items"]
    fn desktop_order_and_locations_agree_with_the_shell() {
        use crate::listing::{self, DESKTOP_PLACE, SortSpec};
        let stop = AtomicBool::new(false);
        let (rows, source) = listing::read_folder(
            Path::new(DESKTOP_PLACE),
            SortSpec::default(),
            &stop,
            false,
            None,
        )
        .unwrap();
        assert!(matches!(source, Source::Desktop(_)));
        assert!(
            rows.iter()
                .all(|entry| entry.is_place() || entry.path.is_absolute())
        );
        let labels = rows
            .iter()
            .filter(|e| e.is_place())
            .map(|e| &e.path)
            .collect::<Vec<_>>();
        let folders = desktop_folders(false);
        let mut targets = folders.iter().map(|(_, path)| path);
        for target in &labels {
            assert!(targets.any(|current| current == *target));
        }
        println!(
            "{} shell links, {} physical files and folders",
            labels.len(),
            rows.len() - labels.len()
        );
        assert!(!labels.is_empty());
        let cancelled = listing::read_folder(
            Path::new(DESKTOP_PLACE),
            SortSpec::default(),
            &AtomicBool::new(true),
            false,
            None,
        );
        assert!(matches!(cancelled, Err(e) if e.kind() == std::io::ErrorKind::Interrupted));
    }

    #[test]
    fn library_writes_go_to_the_shell_default_and_never_the_descriptor() {
        struct Temp(PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                for folder in ["one", "two"] {
                    let _ = fs::remove_dir(self.0.join(folder));
                }
                let _ = fs::remove_file(self.0.join("example.library-ms"));
                let _ = fs::remove_dir(&self.0);
            }
        }
        let path = std::env::temp_dir().join(format!("rsexplorer-save-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let temp = Temp(path);
        let _apartment = shell::Apartment::ole().unwrap();
        for name in ["one", "two"] {
            fs::create_dir(temp.0.join(name)).unwrap();
        }
        let description = temp.0.join("example.library-ms");
        for default in ["two", "one"] {
            // Written by hand. Adding a folder through the Shell, even to a library that is never
            // saved, has Windows index that folder from then on.
            let folders = ["one", "two"].map(|name| {
                format!(
                    "<searchConnectorDescription>\
                     <isDefaultSaveLocation>{0}</isDefaultSaveLocation>\
                     <isDefaultNonOwnerSaveLocation>{0}</isDefaultNonOwnerSaveLocation>\
                     <simpleLocation><url>{1}</url></simpleLocation>\
                     </searchConnectorDescription>",
                    name == default,
                    temp.0.join(name).display()
                )
            });
            fs::write(
                &description,
                format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
                     <libraryDescription xmlns=\"http://schemas.microsoft.com/windows/2009/library\">\
                     <searchConnectorDescriptionList>{}</searchConnectorDescriptionList>\
                     </libraryDescription>",
                    folders.concat()
                ),
            )
            .unwrap();
            let library: IShellLibrary =
                unsafe { CoCreateInstance(&ShellLibrary, None, CLSCTX_INPROC_SERVER) }.unwrap();
            let item = shell::shell_item(&description).unwrap();
            unsafe { library.LoadLibraryFromItem(&item, 0) }.unwrap();
            let listing = Source::Library(Folders::from_shell(&library).unwrap().into());
            assert_eq!(listing.roots().len(), 2);
            assert_eq!(
                listing.destination(&description),
                Some(temp.0.join(default).as_path())
            );
        }
        let missing = Source::Library(
            Folders {
                roots: vec![temp.0.join("one")],
                ..Default::default()
            }
            .into(),
        );
        assert!(missing.destination(&description).is_none());
        assert!(
            Source::Archive(description.clone())
                .destination(&description)
                .is_none()
        );
    }

    #[test]
    fn only_literal_archive_children_are_navigable() {
        let base = Path::new(r"D:\Test.zip\Folder");
        for name in [
            "",
            r"..",
            r"..\sibling",
            r"folder/name",
            r"C:\Other",
            r"\\host\share",
            "NUL",
            "stream:extra",
            "x. ",
            "x\0y",
        ] {
            assert!(archive_child(base, OsStr::new(name), &base.join(name)).is_none());
        }
        assert!(archive_child(base, OsStr::new("x"), &base.join("y")).is_none());
        let alternative = Path::new("D:/Test.zip/Folder");
        assert_eq!(
            archive_child(alternative, OsStr::new("x"), &base.join("x")),
            Some(alternative.join("x"))
        );
        assert!(archive_child(base, OsStr::new("x"), &base.join(r"..\x")).is_none());
        let file = base.join("Résumé (1).txt");
        assert_eq!(
            archive_child(base, file.file_name().unwrap(), &file),
            Some(file)
        );
    }
    #[test]
    fn a_member_is_named_by_the_name_the_archive_was_opened_by() {
        let (short, long) = (
            Path::new(r"C:\Users\LONGNA~1\pack.zip"),
            Path::new(r"C:\Users\Long name\pack.zip"),
        );
        let named = |absolute: &str| as_opened(short, long, absolute.into());
        assert_eq!(
            named(r"C:\Users\Long name\pack.zip\notes\a.txt"),
            short.join(r"notes\a.txt")
        );
        // What is somewhere else stays there, and is then refused.
        for other in [
            r"C:\Users\Long name\other.zip\a.txt",
            r"C:\Users\Long name",
            r"D:\a.txt",
        ] {
            assert_eq!(named(other), Path::new(other));
        }
    }

    /// Programs pass on the temporary folder by its short name, so an archive in it is often
    /// opened by one.
    #[test]
    fn an_archive_opened_by_its_short_name_shows_what_is_in_it() {
        use crate::listing::zip::tests::{Scratch, item, pack};
        use windows::Win32::Storage::FileSystem::GetShortPathNameW;
        let scratch = Scratch::new("a long name for a folder");
        let archive = scratch.0.join("an archive.zip");
        pack(
            &archive,
            b"",
            &[item("top.txt", "x"), item("within/deep.txt", "y")],
        );
        let mut short = vec![0; 1024];
        let length =
            unsafe { GetShortPathNameW(&HSTRING::from(archive.as_path()), Some(&mut short)) };
        let short = PathBuf::from(OsString::from_wide(&short[..length as usize]));
        if !short.as_os_str().as_encoded_bytes().contains(&b'~') {
            println!("Skipped: an archive by its short name. This drive keeps no short names.");
            return;
        }
        const SEEN: Visibility = Visibility {
            show_hidden: false,
            show_protected: false,
        };
        let names = |folder: &Path| {
            let source = Source::Archive(short.clone());
            let mut rows: Vec<_> = source
                .children(folder, SEEN, &false.into())
                .unwrap()
                .into_iter()
                .map(|entry| entry.path.clone())
                .collect();
            rows.sort();
            rows
        };
        assert_eq!(names(&short), [short.join("top.txt"), short.join("within")]);
        let within = short.join("within");
        assert_eq!(names(&within), [within.join("deep.txt")]);
    }

    #[test]
    fn a_downloaded_library_is_not_a_browsing_source() {
        let path = std::env::temp_dir().join("Pictures.library-ms");
        assert!(!registered_library(&path));
        assert!(!opens_here(&path));
    }
}
