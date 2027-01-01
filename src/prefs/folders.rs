//! Folder-specific view settings. Only folders with a customized view
//! enter the bounded store. Directory enumerations never write preferences.
use crate::item_view::panel::PADDING;
use crate::{
    folder_views::FolderView,
    listing::{SortColumn as Field, SortSpec},
};
use gpui::{App, Global};
use std::{
    collections::{HashSet, VecDeque},
    fmt::Write,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::Arc,
};

const MAX_CUSTOM_FOLDERS: usize = 256;
const MAX_FOLDER_UNITS: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Slot {
    field: Field,
    show: Option<bool>,
    width: u16,
    // An inherited width stays in Shell character units across DPI changes.
    characters: u16,
}

impl Slot {
    fn measured_width(self, scale: f32) -> f32 {
        if self.width != 0 {
            return f32::from(self.width) / 2.;
        }
        if self.characters == 0 {
            return crate::details::default_width(self.field, scale);
        }
        crate::column_header::width(self.characters, scale)
    }

    fn visible(self, status: bool, search: bool) -> bool {
        self.show.unwrap_or(match self.field {
            Field::Name | Field::Modified | Field::Kind | Field::Size => true,
            Field::Status => status && !search,
            Field::Folder => search,
            _ => false,
        })
    }
}

/// Keep only built-ins and additional fields actually customized in this
/// folder. History and inactive tabs share immutable column sets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Columns(Arc<Vec<Slot>>);
impl Default for Columns {
    fn default() -> Self {
        let mut slots = Field::ALL
            .iter()
            .map(|&field| Slot {
                field,
                show: None,
                width: 0,
                characters: 0,
            })
            .collect::<Vec<_>>();
        if let Some(status) = slots.iter().position(|s| s.field == Field::Status) {
            slots[1..=status].rotate_right(1);
        }
        Self(Arc::new(slots))
    }
}
impl Columns {
    pub(crate) fn from_template(fields: &[crate::shell::view_settings::Field]) -> Option<Self> {
        let mut slots = Vec::new();
        for spec in fields {
            let Some(field) = Field::named(&spec.name) else {
                continue;
            };
            let usual = match field {
                Field::Name | Field::Title => 20,
                Field::Kind | Field::Folder => 15,
                Field::Modified => 18,
                Field::Tags => 11,
                Field::Size => 10,
                Field::Property(i) => {
                    crate::shell::properties::column(i).map_or(0, |column| column.characters)
                }
                _ => 0,
            };
            if slots.iter().any(|s: &Slot| s.field == field) {
                continue;
            }
            slots.push(Slot {
                field,
                show: Some(true),
                width: 0,
                characters: spec.characters.unwrap_or(usual),
            });
            if field == Field::Name {
                slots.push(Slot {
                    field: Field::Status,
                    show: None,
                    width: 0,
                    characters: 0,
                });
            }
        }
        // A partially registered property handler must not take away the
        // file name or leave the folder with no usable columns.
        if slots.len() < 3 || !slots.iter().any(|s| s.field == Field::Name) {
            return None;
        }
        Some(Self::with_hidden_columns(slots))
    }

    fn from_saved(fields: &[crate::shell::view_settings::SavedColumn]) -> Option<Self> {
        let mut slots = Vec::new();
        for spec in fields {
            let Some(field) = Field::named(&spec.name) else {
                continue;
            };
            if slots.iter().any(|s: &Slot| s.field == field) {
                continue;
            }
            // Shell widths belong to fields. Only the displayed first cell
            // loses space to the pane margin, regardless of which field it is.
            let width = spec.width as f32;
            let width = if (48. ..=crate::column_header::MAX_WIDTH).contains(&width) {
                (width * 2.).round() as u16
            } else {
                0
            };
            slots.push(Slot {
                field,
                show: Some(true),
                width,
                characters: 0,
            });
        }
        if !slots.iter().any(|s| s.field == Field::Name) {
            return None;
        }
        Some(Self::with_hidden_columns(slots))
    }

    /// The columns a folder names itself, as it shows them when nobody has changed them.
    fn from_own(fields: &[crate::listing::OwnField]) -> Self {
        let slots = fields.iter().map(|own| Slot {
            field: own.field,
            show: Some(own.shown || own.field == Field::Name),
            width: 0,
            characters: own.characters,
        });
        Self::with_hidden_columns(slots.collect())
    }

    /// Only what such a folder has. A view kept for it may name other properties, as File
    /// Explorer takes it for a folder of pictures or documents. The rest can still be shown.
    fn limited(&self, fields: &[crate::listing::OwnField]) -> Self {
        let own = Self::from_own(fields);
        let mut slots: Vec<_> = self
            .0
            .iter()
            .filter_map(|slot| {
                fields.iter().find(|usual| usual.field == slot.field)?;
                let usual = own.slot(slot.field);
                Some(Slot {
                    show: Some(slot.visible(false, false)),
                    characters: if slot.characters == 0 {
                        usual.characters
                    } else {
                        slot.characters
                    },
                    ..*slot
                })
            })
            .collect();
        for slot in own.0.iter() {
            if !slots.iter().any(|known| known.field == slot.field) {
                slots.push(Slot {
                    show: Some(false),
                    ..*slot
                });
            }
        }
        Self::with_hidden_columns(slots)
    }

    fn with_hidden_columns(mut slots: Vec<Slot>) -> Self {
        for &field in Field::ALL {
            if !slots.iter().any(|s| s.field == field) {
                slots.push(Slot {
                    field,
                    show: Some(false),
                    width: 0,
                    characters: 0,
                });
            }
        }
        Self(Arc::new(slots))
    }

    pub(crate) fn explorer_columns(
        &self,
        status: bool,
        scale: f32,
    ) -> Vec<crate::shell::view_settings::SavedColumn> {
        self.0
            .iter()
            .filter(|s| s.visible(status, false))
            .map(|slot| crate::shell::view_settings::SavedColumn {
                name: slot.field.canonical().into(),
                width: slot.measured_width(scale).round() as u32,
            })
            .collect()
    }

    pub(crate) fn measured_width(&self, field: Field, scale: f32) -> f32 {
        self.slot(field).measured_width(scale)
    }
    fn slot(&self, field: Field) -> Slot {
        self.0
            .iter()
            .find(|s| s.field == field)
            .copied()
            .unwrap_or(Slot {
                field,
                show: None,
                width: 0,
                characters: 0,
            })
    }
    fn slot_mut(&mut self, field: Field) -> &mut Slot {
        let slots = Arc::make_mut(&mut self.0);
        if let Some(index) = slots.iter().position(|s| s.field == field) {
            return &mut slots[index];
        }
        slots.push(Slot {
            field,
            show: None,
            width: 0,
            characters: 0,
        });
        slots.last_mut().unwrap()
    }
    pub fn iter(&self, status: bool, search: bool) -> impl Iterator<Item = Field> + '_ {
        self.0
            .iter()
            .filter(move |s| s.visible(status, search))
            .map(|s| s.field)
    }
    pub fn measured(
        &self,
        status: bool,
        search: bool,
        scale: f32,
    ) -> impl Iterator<Item = (Field, f32)> + '_ {
        self.0
            .iter()
            .filter(move |s| s.visible(status, search))
            .enumerate()
            .map(move |(index, s)| {
                let leading = if index == 0 { PADDING } else { 0. };
                (s.field, s.measured_width(scale) - leading)
            })
    }
    pub fn shows(&self, field: Field, status: bool, search: bool) -> bool {
        self.slot(field).visible(status, search)
    }
    pub fn show(&mut self, field: Field, visible: bool) {
        if field != Field::Name {
            self.slot_mut(field).show = Some(visible);
        }
    }
    pub fn width(&self, field: Field) -> Option<f32> {
        let value = self.slot(field).width;
        (value != 0).then_some(f32::from(value) / 2.)
    }
    pub fn resize(&mut self, field: Field, width: f32) {
        if width.is_finite() {
            self.slot_mut(field).width =
                (crate::column_header::custom_width(width, false) * 2.).round() as u16;
        }
    }
    pub(crate) fn order_visible(&mut self, order: &[Field], status: bool, search: bool) {
        // Hidden fields keep their previous insertion points. Reorder just the
        // visible slots reported by the native dialog, including the file name.
        if self.iter(status, search).eq(order.iter().copied()) {
            return;
        }
        let slots = order
            .iter()
            .map(|&field| self.slot(field))
            .collect::<Vec<_>>();
        let visible = Arc::make_mut(&mut self.0)
            .iter_mut()
            .filter(|s| s.visible(status, search));
        for (slot, reordered) in visible.zip(slots) {
            *slot = reordered;
        }
    }

    pub fn reorder(&mut self, field: Field, target: Field, after: bool) {
        if field == target {
            return;
        }
        let find = |key| self.0.iter().position(|s| s.field == key);
        let (Some(from), Some(target)) = (find(field), find(target)) else {
            return;
        };
        let to = target + usize::from(after);
        let to = to - usize::from(to > from);
        if from < to {
            Arc::make_mut(&mut self.0)[from..=to].rotate_left(1);
        } else if from > to {
            Arc::make_mut(&mut self.0)[to..=from].rotate_right(1);
        }
    }
}

impl From<crate::shell::view_settings::Mode> for FolderView {
    fn from(mode: crate::shell::view_settings::Mode) -> Self {
        use crate::shell::view_settings::Mode;
        match mode {
            Mode::Details => Self::Details,
            Mode::List => Self::List,
            Mode::Tiles => Self::Tiles,
            Mode::Content => Self::Content,
            Mode::Icons(n) => Self::icons(n),
        }
    }
}

/// Places that are not folders on the disk but have a view of their own.
fn place(path: &Path) -> bool {
    [
        crate::listing::DESKTOP_PLACE,
        crate::listing::HOME_PLACE,
        crate::listing::GALLERY_PLACE,
        crate::places_tree::THIS_PC_PLACE,
    ]
    .into_iter()
    .any(|place| path == Path::new(place))
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub(crate) struct View {
    pub columns: Columns,
    pub mode: FolderView,
    pub sort: SortSpec,
    pub group: Option<SortSpec>,
    /// Results that go on to sort as Windows' template does. Not so once a column is picked.
    pub unpicked: bool,
}

fn write_spec(spec: SortSpec) -> String {
    format!("{}:{}", spec.column.id(), u8::from(spec.descending))
}
fn read_spec(text: &str) -> Option<SortSpec> {
    let (column, dir) = text.split_once(':')?;
    Some(SortSpec {
        column: Field::parse(column)?,
        descending: match dir {
            "1" => true,
            "0" => false,
            _ => return None,
        },
    })
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub(super) struct Book(VecDeque<(PathBuf, View)>);

impl Book {
    pub(super) fn set(&mut self, path: PathBuf, view: View) {
        if (!path.is_absolute() && !place(&path))
            || path
                .as_os_str()
                .encode_wide()
                .take(MAX_FOLDER_UNITS + 1)
                .count()
                > MAX_FOLDER_UNITS
        {
            return;
        }
        self.0.retain(|(p, _)| *p != path);
        self.0.push_back((path, view));
        if self.0.len() > MAX_CUSTOM_FOLDERS {
            self.0.pop_front();
        }
    }
    pub(super) fn merge(&mut self, other: Self) {
        for (path, view) in other.0 {
            self.set(path, view);
        }
    }
    pub(super) fn empty(&self) -> bool {
        self.0.is_empty()
    }
    pub(super) fn append(&self, key: &str, data: &mut String) {
        for (path, view) in &self.0 {
            data.push_str(key);
            data.push('=');
            for unit in path.as_os_str().encode_wide() {
                let _ = write!(data, "{unit:04x}");
            }
            let _ = write!(
                data,
                "|{}|{}{}|{}",
                view.mode.id(),
                if view.unpicked { "*" } else { "" },
                write_spec(view.sort),
                view.group.map(write_spec).unwrap_or_default()
            );
            if view.columns == Columns::default() {
                data.push('\n');
                continue;
            }
            for slot in view.columns.0.iter() {
                let show = match slot.show {
                    None => "a",
                    Some(true) => "y",
                    Some(false) => "n",
                };
                // Original preferences encoded Name without the list padding.
                // Preserve that wire format even after Name moves.
                let width = if slot.field == Field::Name {
                    slot.width.saturating_sub((2. * PADDING) as u16)
                } else {
                    slot.width
                };
                let _ = write!(data, "|{}:{show}:{}", slot.field.id(), width);
                if slot.characters != 0 {
                    let _ = write!(data, ":{}", slot.characters);
                }
            }
            data.push('\n');
        }
    }
    pub(super) fn decode_line(&mut self, line: &str) -> Option<()> {
        let mut parts = line.split('|');
        let path = super::decode_path(parts.next()?)?;
        let mode = FolderView::parse(parts.next()?)?;
        let sort = parts.next()?;
        let (unpicked, sort) = match sort.strip_prefix('*') {
            Some(sort) => (true, sort),
            None => (false, sort),
        };
        let sort = read_spec(sort)?;
        let group = match parts.next()? {
            "" => None,
            s => Some(read_spec(s)?),
        };
        let mut columns = Columns::default();
        let mut seen = HashSet::new();
        let mut ordered = Vec::new();
        for raw in parts {
            let mut values = raw.split(':');
            let name = values.next()?;
            let Some(field) = Field::parse(name) else {
                // An uninstalled handler must not discard all other columns.
                if name.contains('.') {
                    continue;
                }
                return None;
            };
            if !seen.insert(field) {
                return None;
            }
            let show = match values.next()? {
                "y" => Some(true),
                "n" => Some(false),
                "a" => None,
                _ => return None,
            };
            if field == Field::Name && show == Some(false) {
                return None;
            }
            let width = values.next()?.parse::<u16>().ok()?;
            let characters = match values.next() {
                Some(n) => n.parse::<u16>().ok().filter(|n| (4..=128).contains(n))?,
                None => 0,
            };
            if values.next().is_some() || width != 0 && !(96..=4096).contains(&width) {
                return None;
            }
            let width = if field == Field::Name && width != 0 {
                width + (2. * PADDING) as u16
            } else {
                width
            };
            ordered.push(Slot {
                field,
                show,
                width,
                characters,
            });
        }
        if !ordered.is_empty() && !seen.contains(&Field::Name) {
            return None;
        }
        ordered.extend(
            columns
                .0
                .iter()
                .copied()
                .filter(|s| !seen.contains(&s.field)),
        );
        columns.0 = Arc::new(ordered);
        self.set(
            path,
            View {
                mode,
                sort,
                group,
                columns,
                unpicked,
            },
        );
        Some(())
    }
}

/// What a folder's type goes by, from the names this scan has already returned. Two thirds of what
/// is in it have to be of one kind. Never look into folders or open a file.
pub(crate) fn contents(
    entries: &[crate::listing::Entry],
    synced: bool,
) -> crate::shell::view_settings::Contents {
    let kinds = entries.iter().take(SAMPLE).map(|entry| {
        (!entry.is_dir)
            .then(|| crate::shell::kind::perceived(crate::listing::extension(&entry.path)))
            .flatten()
    });
    crate::shell::view_settings::Contents {
        kind: most(kinds),
        synced: synced || entries.first().is_some_and(|entry| entry.sync.is_some()),
    }
}

/// Windows looks no further than this.
const SAMPLE: usize = 90;

fn most(kinds: impl Iterator<Item = Option<&'static str>>) -> Option<&'static str> {
    // Where two are as frequent, the first of these.
    const TYPES: [&str; 4] = ["Documents", "Music", "Pictures", "Videos"];
    let mut counts = [0; TYPES.len()];
    let mut total = 0;
    for kind in kinds {
        total += 1;
        if let Some(slot) = kind.and_then(|kind| TYPES.iter().position(|known| *known == kind)) {
            counts[slot] += 1;
        }
    }
    let needed = (total * 2 / 3).max(1);
    let slot = counts.iter().position(|&count| count >= needed)?;
    Some(TYPES[slot])
}

/// What File Explorer has for a folder besides how it is shown.
pub(crate) struct Inherited {
    /// Where it keeps the folder's columns, if they have been changed there.
    pub bag: Option<String>,
    /// The columns the menus offer in a folder of this type, and whether it shows them at first.
    pub listed: Arc<[(Field, bool)]>,
}

impl View {
    /// A folder that names its own columns, such as a compressed one. It opens the way File
    /// Explorer last left it, and as the folder itself asks if it has not been open before.
    pub(crate) fn inherit_own(
        &mut self,
        path: &Path,
        fields: &[crate::listing::OwnField],
        (usual, kind): (FolderView, Option<&str>),
        inherit_view: bool,
    ) {
        if !inherit_view {
            self.columns = if self.columns == Columns::default() {
                Columns::from_own(fields)
            } else {
                self.columns.limited(fields)
            };
            return;
        }
        let saved = crate::shell::view_settings::saved(path, kind).unwrap_or_default();
        let has = |field: &Field| fields.iter().any(|own| own.field == *field);
        let order = |(name, descending): (String, bool)| {
            Some(SortSpec {
                column: Field::named(&name).filter(|field| has(field) || field.is_location())?,
                descending,
            })
        };
        *self = Self {
            mode: saved.mode.map_or(usual, FolderView::from),
            sort: saved.sort.and_then(order).unwrap_or_default(),
            group: saved.group.and_then(order),
            unpicked: false,
            columns: Columns::from_saved(&saved.columns)
                .map_or_else(|| Columns::from_own(fields), |kept| kept.limited(fields)),
        };
    }

    /// Resolve the initial layout in the same worker as the directory,
    /// before publishing anything clickable to the UI.
    pub(crate) fn inherit(
        &mut self,
        path: &Path,
        contents: crate::shell::view_settings::Contents,
        inherit_view: bool,
    ) -> Inherited {
        use crate::shell::view_settings;
        let mut listed = Vec::new();
        let bag = self.inherit_from(path, contents, inherit_view, &mut listed);
        if listed.is_empty() {
            listed = view_settings::listed("Generic");
        }
        let listed = listed
            .into_iter()
            .filter_map(|(field, shown)| Some((Field::named(&field.name)?, shown)))
            .collect();
        Inherited { bag, listed }
    }

    fn inherit_from(
        &mut self,
        path: &Path,
        contents: crate::shell::view_settings::Contents,
        inherit_view: bool,
        listed: &mut Vec<(&'static crate::shell::view_settings::Field, bool)>,
    ) -> Option<String> {
        use crate::shell::view_settings;
        // The Linux namespace uses the Shell's fixed logical Details widths
        // even at 96 DPI. Never inspect remote Shell bags during a WSL load.
        if crate::listing::paths::wsl_distribution(path).is_some() {
            if inherit_view {
                self.mode = FolderView::Details;
                for (field, width) in [
                    (Field::Name, 306.),
                    (Field::Modified, 162.),
                    (Field::Kind, 135.),
                    (Field::Size, 90.),
                ] {
                    self.columns.resize(field, width);
                }
            }
            return None;
        }
        super::finish_column_writes();
        let shell = view_settings::read(path, contents)?;
        *listed = shell.listed;
        if inherit_view {
            if let Some(layout) = shell.mode {
                self.mode = layout.into();
            }
            let order = |(name, descending): (String, bool)| {
                Some(SortSpec {
                    column: Field::named(&name)?,
                    descending,
                })
            };
            self.sort = shell.sort.and_then(order).unwrap_or(self.sort);
            self.group = shell.group.and_then(order);
        }
        if let Some(columns) = Columns::from_saved(&shell.saved_columns) {
            self.columns = columns;
            return shell
                .column_bag
                .filter(|_| crate::shell::content::fixed_drive(path));
        }
        if inherit_view && let Some(columns) = Columns::from_template(shell.columns) {
            self.columns = columns;
        }
        // The type of a synced folder has a Status column, also after the provider has left.
        let is_status =
            |field: &view_settings::Field| Field::named(&field.name) == Some(Field::Status);
        if inherit_view
            && listed
                .iter()
                .any(|(field, shown)| *shown && is_status(field))
        {
            self.columns.show(Field::Status, true);
        }
        None
    }
}

struct Views {
    book: Book,
    /// What was chosen for the results of searches in each folder.
    results: Book,
    base: View,
    persist: bool,
}
impl Global for Views {}

impl Book {
    fn initial(&self, path: &Path, base: impl FnOnce() -> View) -> (View, bool) {
        match self.0.iter().rev().find(|(p, _)| p == path) {
            Some((_, saved)) => (saved.clone(), false),
            None if path == Path::new(crate::listing::DESKTOP_PLACE) => (
                View {
                    mode: FolderView::Tiles,
                    ..View::default()
                },
                true,
            ),
            None => (base(), true),
        }
    }
}

impl Views {
    fn initial(&self, path: &Path) -> (View, bool) {
        self.book.initial(path, || self.base.clone())
    }
}

fn base_view(prefs: &super::Preferences) -> View {
    View {
        mode: prefs.folder_view,
        sort: prefs.sort,
        ..View::default()
    }
}

pub(crate) fn opening_view(path: &Path, prefs: Option<&super::Preferences>) -> (View, bool) {
    match prefs {
        Some(prefs) => prefs.folders.initial(path, || base_view(prefs)),
        None => Book::default().initial(path, View::default),
    }
}

pub(crate) fn install(prefs: Option<&mut super::Preferences>, cx: &mut App) {
    if !cx.has_global::<Views>() {
        let persist = prefs.is_some();
        let base = prefs.as_deref().map(base_view).unwrap_or_default();
        let (book, results) = prefs
            .map(|p| {
                (
                    std::mem::take(&mut p.folders),
                    std::mem::take(&mut p.results),
                )
            })
            .unwrap_or_default();
        cx.set_global(Views {
            base,
            book,
            results,
            persist,
        });
    }
}

pub(crate) fn initial(path: &Path, cx: &App) -> (View, bool) {
    cx.try_global::<Views>()
        .map(|views| views.initial(path))
        .unwrap_or_else(|| (View::default(), true))
}

/// What was last chosen for the results of searches in a folder.
pub(crate) fn results(path: &Path, cx: &App) -> Option<View> {
    let saved = &cx.try_global::<Views>()?.results.0;
    saved
        .iter()
        .rev()
        .find(|(p, _)| p == path)
        .map(|(_, view)| view.clone())
}

pub(crate) fn save_results(path: &Path, view: View, cx: &mut App) {
    if cx.try_global::<Views>().is_none() || results(path, cx).as_ref() == Some(&view) {
        return;
    }
    let views = cx.global_mut::<Views>();
    views.results.set(path.to_owned(), view.clone());
    if views.persist {
        super::enqueue(super::Change::Results(path.to_owned(), view));
    }
}

pub(crate) fn forget_local_columns(path: &Path, cx: &mut App) {
    let Some(views) = cx.try_global::<Views>() else {
        return;
    };
    let (mut view, inherit) = views.initial(path);
    if !inherit && view.columns != Columns::default() {
        view.columns = Columns::default();
        save(path, view, cx);
    }
}

pub(crate) fn save(path: &Path, view: View, cx: &mut App) {
    if (!path.is_absolute() && path != Path::new(crate::listing::DESKTOP_PLACE))
        || cx.try_global::<Views>().is_none()
    {
        return;
    }
    // Explicitly choosing Details must survive reopening a folder whose
    // Windows default is Large, even when Details is our global default.
    let (previous, inherit) = initial(path, cx);
    if !inherit && previous == view {
        return;
    }
    let views = cx.global_mut::<Views>();
    views.book.set(path.to_owned(), view.clone());
    if views.persist {
        super::enqueue(super::Change::Folder(path.to_owned(), view));
    }
}
