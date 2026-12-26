//! Grouping runs on the listing worker. It partitions an already sorted
//! snapshot, so changing the sort direction does not reorder the headings.
//! Extra properties are read only if the user selects one of their columns.
mod initials;

use super::{Entry, NaturalName, SortColumn, SortSpec};
use crate::locale::{Text, tr};
use crate::{
    search,
    shell::{self, content, properties::Range as Scale},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};
use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        UI::Shell::{
            IShellItem2,
            PropertiesSystem::{GPS_BESTEFFORT, GPS_PREFERQUERYPROPERTIES, IPropertyStore},
        },
    },
    core::{Interface, w},
};

pub(crate) struct Property<'a> {
    column: SortColumn,
    key: Option<PROPERTYKEY>,
    scale: Scale,
    siblings: shell::items::Siblings,
    _apartment: Option<shell::Apartment>,
    cancel: &'a AtomicBool,
}

/// Reuse one metadata query and one property store across all the requested
/// fields for this row. Both resources die on the worker that acquired them.
pub(crate) struct RowProperties<'a> {
    pub entry: &'a Entry,
    metadata: std::cell::OnceCell<Option<std::fs::Metadata>>,
    item: std::cell::OnceCell<Option<IShellItem2>>,
    store: std::cell::OnceCell<Option<IPropertyStore>>,
}
impl<'a> RowProperties<'a> {
    pub fn new(entry: &'a Entry) -> Self {
        Self {
            entry,
            metadata: Default::default(),
            item: Default::default(),
            store: Default::default(),
        }
    }
    fn metadata(&self) -> Option<&std::fs::Metadata> {
        self.metadata
            .get_or_init(|| std::fs::symlink_metadata(&self.entry.path).ok())
            .as_ref()
    }
    pub(crate) fn item(&self, siblings: &shell::items::Siblings) -> Option<&IShellItem2> {
        self.item
            .get_or_init(|| {
                let path = &self.entry.path;
                if !content::local_drive(path) || !content::readable(self.metadata()?) {
                    return None;
                }
                siblings.item(path)?.cast().ok()
            })
            .as_ref()
    }
    pub(crate) fn store(&self, siblings: &shell::items::Siblings) -> Option<&IPropertyStore> {
        self.store
            .get_or_init(|| {
                let item = self.item(siblings)?;
                if !self.entry.is_dir
                    && (self.entry.shortcut() || !content::preview_allowed(&self.entry.path))
                {
                    return None;
                }
                unsafe { item.GetPropertyStore(GPS_BESTEFFORT | GPS_PREFERQUERYPROPERTIES) }.ok()
            })
            .as_ref()
    }
}

impl<'a> Property<'a> {
    pub(crate) fn reader(column: SortColumn, cancel: &'a AtomicBool) -> Self {
        if let SortColumn::Property(index) = column {
            let apartment = shell::Apartment::initialize().ok();
            let key = apartment
                .as_ref()
                .and_then(|_| Some(shell::properties::column(index)?.key));
            return Self {
                column,
                key,
                scale: shell::properties::range(column.canonical()),
                siblings: Default::default(),
                _apartment: apartment,
                cancel,
            };
        }
        let field = match column {
            SortColumn::Authors => Some(w!("System.Author")),
            SortColumn::Tags => Some(w!("System.Keywords")),
            SortColumn::Title => Some(w!("System.Title")),
            SortColumn::Dimensions => Some(w!("System.Image.Dimensions")),
            _ => None,
        };
        let apartment = field.and_then(|_| shell::Apartment::initialize().ok());
        let key = field
            .filter(|_| apartment.is_some())
            .and_then(shell::properties::key);
        let scale = if key.is_some() {
            shell::properties::range(column.canonical())
        } else {
            Scale::Each
        };
        Self {
            column,
            key,
            scale,
            siblings: Default::default(),
            _apartment: apartment,
            cancel,
        }
    }
    pub(crate) fn date(&self, entry: &Entry) -> Option<SystemTime> {
        self.row_date(&RowProperties::new(entry))
    }
    pub(crate) fn row_date(&self, row: &RowProperties<'_>) -> Option<SystemTime> {
        if self.cancel.load(Ordering::Relaxed) {
            return None;
        }
        if self.column == SortColumn::Modified {
            return row.entry.modified;
        }
        if matches!(self.column, SortColumn::Property(_)) {
            return shell::properties::date(row.store(&self.siblings)?, &self.key?);
        }
        if let super::Details::Disk {
            created, accessed, ..
        } = row.entry.details
        {
            return shell::folder::time_from_ticks(if self.column == SortColumn::Accessed {
                accessed
            } else {
                created
            });
        }
        let metadata = row.metadata()?;
        if self.column == SortColumn::Accessed {
            metadata.accessed().ok()
        } else {
            metadata.created().ok()
        }
    }
    pub(crate) fn number(&self, entry: &Entry) -> Option<i128> {
        if self.cancel.load(Ordering::Relaxed) {
            return None;
        }
        if entry.archive().is_some() {
            return entry.cell(self.column)?.number.map(i128::from);
        }
        let ty = self.column.property()?.data_type;
        shell::properties::number(
            RowProperties::new(entry).store(&self.siblings)?,
            &self.key?,
            ty,
        )
    }
    pub(crate) fn text(&self, entry: &Entry) -> Option<String> {
        self.row_text(&RowProperties::new(entry))
    }
    pub(crate) fn row_text(&self, row: &RowProperties<'_>) -> Option<String> {
        if self.cancel.load(Ordering::Relaxed) {
            return None;
        }
        let entry = row.entry;
        if entry.archive().is_some()
            && matches!(self.column, SortColumn::Property(_) | SortColumn::Folder)
        {
            return Some(entry.cell(self.column)?.text.to_string());
        }
        match self.column {
            SortColumn::Property(_) if self.column.id() == "System.FileName" => {
                return Some(entry.name().to_owned());
            }
            SortColumn::Property(_) if self.column.id() == "System.ItemPathDisplay" => {
                return Some(entry.path.to_string_lossy().into_owned());
            }
            SortColumn::Folder => return super::folder_label(&entry.path),
            SortColumn::Extension => {
                let extension = super::extension(&entry.path);
                return (!entry.is_dir && !extension.is_empty())
                    .then(|| format!(".{}", extension.to_string_lossy()));
            }
            SortColumn::Attributes => {
                use std::os::windows::fs::MetadataExt;
                let flags = if let super::Details::Disk { flags, .. } = entry.details {
                    flags
                } else {
                    row.metadata()?.file_attributes()
                };
                return Some(
                    [
                        (1, 'R'),
                        (2, 'H'),
                        (4, 'S'),
                        (16, 'D'),
                        (32, 'A'),
                        (512, 'P'),
                        (1024, 'L'),
                        (2048, 'C'),
                        (4096, 'O'),
                        (8192, 'I'),
                        (16384, 'E'),
                    ]
                    .into_iter()
                    .filter_map(|(bit, symbol)| (flags & bit != 0).then_some(symbol))
                    .collect(),
                );
            }
            _ => {}
        }
        let key = self.key?;
        if entry.is_dir && !matches!(self.column, SortColumn::Property(_)) {
            return None;
        }
        shell::properties::formatted(row.store(&self.siblings)?, &key)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Group {
    /// The folders of a library have where they are on a second line.
    pub label: Arc<str>,
    pub items: Range<usize>,
}

#[derive(Clone, Default)]
pub(crate) struct Grouping {
    pub by: Option<SortSpec>,
    pub groups: Arc<[Group]>,
    pub collapsed: std::collections::HashSet<Arc<str>>,
}

impl Grouping {
    pub fn replace(&mut self, groups: Arc<[Group]>) {
        self.groups = groups;
        self.retain_folds();
    }
    pub(crate) fn retain_folds(&mut self) {
        if !self.collapsed.is_empty() {
            self.collapsed = self
                .groups
                .iter()
                .filter_map(|g| self.collapsed.get(&g.label).cloned())
                .collect();
        }
    }

    pub fn visible_count(&self, total: usize) -> usize {
        if self.collapsed.is_empty() {
            return total;
        }
        total.saturating_sub(
            self.groups
                .iter()
                .filter(|g| self.collapsed.contains(&g.label))
                .map(|g| g.items.len())
                .sum(),
        )
    }

    pub fn is_hidden(&self, index: usize) -> bool {
        if self.collapsed.is_empty() {
            return false;
        }
        let i = self.groups.partition_point(|g| g.items.end <= index);
        self.groups
            .get(i)
            .is_some_and(|g| self.collapsed.contains(&g.label))
    }

    pub fn first_visible(&self, count: usize) -> Option<usize> {
        if count == 0 {
            return None;
        }
        if self.collapsed.is_empty() {
            return Some(0);
        }
        self.groups
            .iter()
            .find(|g| !g.items.is_empty() && !self.collapsed.contains(&g.label))
            .map(|g| g.items.start)
            .filter(|&i| i < count)
    }

    pub fn expand_item(&mut self, index: usize) {
        if self.collapsed.is_empty() {
            return;
        }
        let i = self.groups.partition_point(|g| g.items.end <= index);
        if let Some(group) = self.groups.get(i) {
            self.collapsed.remove(&group.label);
        }
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Missing,
    Band(u8, &'static str),
    Text(NaturalName),
}

impl Key {
    fn label(self) -> Arc<str> {
        match self {
            Self::Missing => tr(Text::Unspecified).into(),
            Self::Band(_, name) => name.into(),
            Self::Text(text) => String::from_utf16_lossy(&text.0).into(),
        }
    }
    fn size(value: Option<u64>) -> Self {
        let Some(n) = value else {
            return Self::Missing;
        };
        // A search counts 16 KB among the tiny ones, and a group among the small.
        let band = match n {
            16_384 => search::SizeBand::Small,
            _ => search::SizeBand::for_bytes(n),
        };
        Self::Band(band as u8, band.label())
    }
    /// Where a text sorts decides, not its first character: "-draft" is among the letters, and
    /// "Über" with those of U.
    fn name(name: &str) -> Self {
        Self::name_in(name, crate::locale::sorting())
    }
    fn name_in(name: &str, region: &windows::core::HSTRING) -> Self {
        // The last is the first letter Windows sorts after all that begin with Z.
        static EDGES: std::sync::LazyLock<[NaturalName; 5]> =
            std::sync::LazyLock::new(|| ["0", "a", "i", "q", "ʒ"].map(NaturalName::new));
        let script = initials::of(region);
        let other = Self::Band(4 + script.len() as u8, tr(Text::Other));
        let whole = NaturalName::new(name);
        match EDGES.partition_point(|edge| edge.cmp_in(&whole, region).is_le()) {
            0 => other,
            1 => Self::Band(0, "0 – 9"),
            2 => Self::Band(1, "A – H"),
            3 => Self::Band(2, "I – P"),
            4 => Self::Band(3, "Q – Z"),
            _ => initials::find(script, name, region)
                .map_or(other, |at| Self::Band(4 + at as u8, script[at].label())),
        }
    }
    fn date(value: Option<SystemTime>, now: Option<&search::Date>) -> Self {
        match (value.and_then(search::local_date), now) {
            (Some(date), Some(now)) => Self::day(&date, now),
            _ => Self::Missing,
        }
    }
    fn day(date: &search::Date, now: &search::Date) -> Self {
        let week_start = now.days - search::weekday(now.days);
        let month = |date: &search::Date| date.year * 12 + date.month as i32;
        let (band, text) = match date.days - now.days {
            0 => (7, Text::Today),
            -1 => (6, Text::Yesterday),
            1 => (8, Text::Tomorrow),
            ..0 if date.days >= week_start => (5, Text::EarlierThisWeek),
            ..0 if date.days >= week_start - 7 => (4, Text::LastWeek),
            ..0 if month(date) == month(now) => (3, Text::EarlierThisMonth),
            ..0 if month(date) == month(now) - 1 => (2, Text::LastMonth),
            ..0 if date.year == now.year => (1, Text::EarlierThisYear),
            ..0 => (0, Text::LongAgo),
            _ if date.days < week_start + 7 => (9, Text::LaterThisWeek),
            _ if date.days < week_start + 14 => (10, Text::NextWeek),
            _ if month(date) == month(now) => (11, Text::LaterThisMonth),
            _ if date.year == now.year => (12, Text::LaterThisYear),
            _ => (13, Text::InTheFuture),
        };
        Self::Band(band, tr(text))
    }
}

impl Property<'_> {
    fn key(&self, item: &Entry, today: Option<&search::Date>) -> Key {
        match self.column {
            SortColumn::Name => Key::name(item.name()),
            SortColumn::Kind => Key::Text(NaturalName::new(&item.kind)),
            SortColumn::Size => Key::size(item.size),
            field if field.is_date() => Key::date(self.date(item), today),
            SortColumn::Status => item
                .sync_state()
                .and_then(crate::details::provider_status)
                .map_or(Key::Missing, |(_, label)| {
                    Key::Text(NaturalName::new(label))
                }),
            _ => self.value(item).unwrap_or(Key::Missing),
        }
    }

    fn value(&self, item: &Entry) -> Option<Key> {
        // What a compressed folder says of its items is all there is of them.
        if item.archive().is_none() {
            match &self.scale {
                Scale::Named(names) => {
                    let row = RowProperties::new(item);
                    let (index, label) = names.find(row.store(&self.siblings)?, &self.key?)?;
                    return Some(Key::Band(index, label));
                }
                Scale::Size => {
                    return Some(Key::size(u64::try_from(self.number(item)?).ok()));
                }
                Scale::Letters => return Some(Key::name(&self.text(item)?)),
                Scale::Each => {}
            }
        }
        Some(Key::Text(NaturalName::new(&self.text(item)?)))
    }
}

/// The groups in their order. Windows puts what has no value after everything that has one.
pub(crate) fn in_order<K, T>(
    parts: BTreeMap<K, T>,
    missing: impl Fn(&K) -> bool,
    descending: bool,
) -> Vec<(K, T)> {
    let mut parts: Vec<_> = parts.into_iter().collect();
    if parts.first().is_some_and(|(key, _)| missing(key)) {
        parts.rotate_left(1);
    }
    if descending {
        parts.reverse();
    }
    parts
}

/// A filter and its matching group use exactly the same property reader,
/// date boundaries, size ranges and natural comparison.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Value(Key);
impl Value {
    pub fn label(&self) -> Arc<str> {
        self.0.clone().label()
    }
    pub fn name(name: &str) -> Self {
        Self(Key::name(name))
    }
    pub fn text(text: &str) -> Self {
        if text.is_empty() {
            Self::missing()
        } else {
            Self(Key::Text(NaturalName::new(text)))
        }
    }
    pub fn missing() -> Self {
        Self(Key::Missing)
    }
    pub fn is_missing(&self) -> bool {
        self.0 == Key::Missing
    }
    pub fn size(bytes: Option<u64>) -> Self {
        Self(Key::size(bytes))
    }
    pub fn date(time: Option<SystemTime>, today: Option<&search::Date>) -> Self {
        Self(Key::date(time, today))
    }
    pub fn band(index: u8, label: &'static str) -> Self {
        Self(Key::Band(index, label))
    }
}

pub(crate) type Values = BTreeSet<Value>;

/// The menu operates on one complete set of checks at a time. A preview
/// and an Escape rollback each require just one sort or reindex.
#[derive(Clone)]
pub(crate) struct Filters<F = SortColumn>(BTreeMap<F, Arc<Values>>);
impl<F> Default for Filters<F> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}
impl<F: Ord + Copy> Filters<F> {
    pub fn empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn active(&self, field: F) -> bool {
        self.0.contains_key(&field)
    }
    pub fn selected(&self, field: F) -> Values {
        self.0
            .get(&field)
            .map(|values| (**values).clone())
            .unwrap_or_default()
    }
    pub fn set(&mut self, field: F, values: Values) {
        if values.is_empty() {
            self.0.remove(&field);
        } else {
            self.0.insert(field, Arc::new(values));
        }
    }
    pub fn clear(&mut self, field: Option<F>) {
        if let Some(field) = field {
            self.0.remove(&field);
        } else {
            self.0.clear();
        }
    }
    pub fn matches(&self, mut value: impl FnMut(F) -> Value) -> bool {
        self.0
            .iter()
            .all(|(&field, values)| values.contains(&value(field)))
    }
}

impl Filters {
    pub(crate) fn choices(
        &self,
        field: SortColumn,
        entries: &[Entry],
        cancel: &AtomicBool,
    ) -> Values {
        let reader = Property::reader(field, cancel);
        let today = search::local_date(SystemTime::now());
        let others = self
            .0
            .iter()
            .filter(|(other, _)| **other != field)
            .map(|(&other, values)| (Property::reader(other, cancel), values))
            .collect::<Vec<_>>();
        if field == SortColumn::Status || self.active(SortColumn::Status) {
            super::resolve_status(entries.iter(), cancel);
        }
        entries
            .iter()
            .take_while(|_| !cancel.load(Ordering::Relaxed))
            .filter(|row| {
                others
                    .iter()
                    .all(|(p, values)| values.contains(&Value(p.key(row, today.as_ref()))))
            })
            .map(|entry| Value(reader.key(entry, today.as_ref())))
            .collect()
    }

    pub fn apply(
        &self,
        entries: Vec<Entry>,
        cancel: &AtomicBool,
    ) -> (Vec<Entry>, Option<Arc<Vec<Entry>>>) {
        if self.empty() {
            return (entries, None);
        }
        if self.active(SortColumn::Status) {
            super::resolve_status(entries.iter(), cancel);
        }
        let today = search::local_date(SystemTime::now());
        let readers = self
            .0
            .iter()
            .map(|(&field, values)| (Property::reader(field, cancel), values))
            .collect::<Vec<_>>();
        let mut filtered = Vec::new();
        for entry in &entries {
            if cancel.load(Ordering::Relaxed) {
                return (Vec::new(), None);
            }
            if readers
                .iter()
                .all(|(reader, values)| values.contains(&Value(reader.key(entry, today.as_ref()))))
            {
                filtered.push(entry.clone());
            }
        }
        (filtered, Some(Arc::new(entries)))
    }
}

/// What is in each folder of a library, in the library's order.
fn by_location(
    entries: Vec<Entry>,
    descending: bool,
    roots: &[PathBuf],
) -> (Vec<Entry>, Arc<[Group]>) {
    let mut parts = vec![Vec::new(); roots.len()];
    let mut rest = Vec::new();
    for entry in entries {
        let root = roots
            .iter()
            .position(|root| entry.path.parent() == Some(root));
        root.map_or(&mut rest, |root| &mut parts[root]).push(entry);
    }
    let labels = roots.iter().map(|root| {
        let name = super::shell_name(root)
            .or_else(|| Some(root.file_name()?.to_string_lossy().into_owned()))
            .unwrap_or_else(|| root.display().to_string());
        match root.parent() {
            Some(parent) => format!("{name}\n{}", parent.display()).into(),
            None => name.into(),
        }
    });
    let mut parts: Vec<(Arc<str>, Vec<Entry>)> = labels.zip(parts).collect();
    parts.push((tr(Text::Unspecified).into(), rest));
    if descending {
        parts.reverse();
    }
    let mut ordered = Vec::new();
    let mut groups = Vec::new();
    for (label, items) in parts.into_iter().filter(|(_, items)| !items.is_empty()) {
        let start = ordered.len();
        ordered.extend(items);
        groups.push(Group {
            label,
            items: start..ordered.len(),
        });
    }
    (ordered, groups.into())
}

/// `roots` are the folders of the library that is shown, if one is.
pub(crate) fn partition(
    entries: Vec<Entry>,
    by: Option<SortSpec>,
    roots: &[PathBuf],
    cancel: &AtomicBool,
) -> (Vec<Entry>, Arc<[Group]>) {
    let Some(by) = by else {
        return (entries, Arc::default());
    };
    if by.column.is_location() {
        return by_location(entries, by.descending, roots);
    }
    if by.column == SortColumn::Status {
        super::resolve_status(entries.iter(), cancel);
    }
    let reader = Property::reader(by.column, cancel);
    let today = search::local_date(SystemTime::now());
    // Values that differ only in case are one group. It is called what the first item by name
    // has, in whatever order the items are.
    struct Part {
        label: Key,
        first: Entry,
        items: Vec<Entry>,
    }
    let mut partitions = BTreeMap::<Key, Part>::new();
    let count = entries.len();
    for item in entries {
        if cancel.load(Ordering::Relaxed) {
            return (Vec::new(), Arc::default());
        }
        let key = reader.key(&item, today.as_ref());
        if let Some(part) = partitions.get_mut(&key) {
            if let (Key::Text(old), Key::Text(new)) = (&part.label, &key)
                && old.0 != new.0
                && NaturalName::new(item.name()) < NaturalName::new(part.first.name())
            {
                part.label = key;
                part.first = item.clone();
            }
            part.items.push(item);
        } else {
            let part = Part {
                label: key.clone(),
                first: item.clone(),
                items: vec![item],
            };
            partitions.insert(key, part);
        }
    }
    let mut ordered = Vec::with_capacity(count);
    let mut groups = Vec::with_capacity(partitions.len());
    for (_, part) in in_order(partitions, |key| *key == Key::Missing, by.descending) {
        let start = ordered.len();
        ordered.extend(part.items);
        groups.push(Group {
            label: part.label.label(),
            items: start..ordered.len(),
        });
    }
    (ordered, groups.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn entry(name: &str, kind: &str) -> Entry {
        Entry::new(super::super::Record {
            path: name.into(),
            details: Default::default(),
            is_dir: false,
            size: None,
            modified: None,
            kind: kind.into(),
            suffix: Default::default(),
            sync: None,
        })
    }
    #[test]
    fn a_library_says_where_each_of_its_folders_is() {
        let column = SortColumn::named("System.ItemSearchLocation").unwrap();
        let roots = [
            PathBuf::from(r"C:\rsexplorer-none\Mine"),
            PathBuf::from(r"C:\rsexplorer-none\Shared"),
        ];
        let entries = || {
            [r"Shared\a.txt", r"Mine\b.txt", r"Shared\c.txt"]
                .map(|name| entry(&format!(r"C:\rsexplorer-none\{name}"), "Text"))
                .to_vec()
        };
        let names = |descending| {
            let by = Some(SortSpec { column, descending });
            let (ordered, groups) = partition(entries(), by, &roots, &AtomicBool::new(false));
            let names: Vec<_> = ordered.iter().map(|e| e.name().to_owned()).collect();
            let groups: Vec<_> = groups
                .iter()
                .map(|g| (g.label.to_string(), g.items.clone()))
                .collect();
            (names, groups)
        };
        let (ordered, groups) = names(false);
        assert_eq!(ordered, ["b.txt", "a.txt", "c.txt"]);
        assert_eq!(
            groups,
            [
                ("Mine\nC:\\rsexplorer-none".to_owned(), 0..1),
                ("Shared\nC:\\rsexplorer-none".to_owned(), 1..3)
            ]
        );
        assert_eq!(names(true).0, ["a.txt", "c.txt", "b.txt"]);
    }
    #[test]
    fn photo_date_orders_actual_timestamps_and_groups_by_calendar_period() {
        use super::super::{Record, sort_entries};
        use std::{
            fs::{self, File, FileTimes},
            os::windows::fs::FileTimesExt,
            time::Duration,
        };
        let column = SortColumn::parse("System.ItemDate").expect("Windows Date column");
        assert!(column.is_date());
        let root =
            std::env::temp_dir().join(format!("rsexplorer-item-date-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let make = |name: &str, seconds: u64, wide: u32| {
            let path = root.join(name);
            image::RgbaImage::new(wide, 4).save(&path).unwrap();
            let time = SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
            let file = File::options().write(true).open(&path).unwrap();
            file.set_times(FileTimes::new().set_modified(time).set_created(time))
                .unwrap();
            Record::file(path, false, None, Some(time), false)
        };
        // January is newer than the preceding December, but sorts before
        // it when a localized month/day string is compared as text.
        let mut entries = [
            make("A.png", 1_578_096_000, 13),
            make("B.png", 1_576_713_600, 4),
        ];
        let flag = AtomicBool::new(false);
        let read = Property::reader(column, &flag);
        let dates = entries.clone().map(|e| read.date(&e));
        let expected = entries.clone().map(|e| e.modified);
        sort_entries(
            &mut entries,
            SortSpec {
                column,
                descending: false,
            },
            &flag,
        );
        let ascending = entries[0].name().to_owned();
        sort_entries(
            &mut entries,
            SortSpec {
                column,
                descending: true,
            },
            &flag,
        );
        let descending = entries[0].name().to_owned();
        let labels = Filters::default().choices(column, &entries, &flag);
        let image_width = SortColumn::parse("System.Image.HorizontalSize")
            .map(|field| Property::reader(field, &flag).number(&entries[0]));
        drop(read);
        for row in entries {
            fs::remove_file(&row.path).unwrap();
        }
        fs::remove_dir(root).unwrap();
        assert_eq!(dates, expected);
        assert_eq!(ascending, "B.png");
        assert_eq!(descending, "A.png");
        assert_eq!(labels.len(), 1);
        assert!(matches!(labels.first().unwrap().0, Key::Band(..)));
        if let Some(width) = image_width {
            assert_eq!(width, Some(13));
        }
    }

    #[test]
    fn order_is_stable_inside_a_group_in_both_directions() {
        let items = vec![entry("a", "text"), entry("b", "JSON"), entry("c", "Text")];
        for descending in [true, false] {
            let (ordered, groups) = partition(
                items.clone(),
                Some(SortSpec {
                    column: SortColumn::Kind,
                    descending,
                }),
                &[],
                &false.into(),
            );
            assert_eq!(groups.len(), 2);
            let text = groups
                .iter()
                .find(|group| group.label.as_ref() == "text")
                .unwrap();
            assert_eq!(text.items.len(), 2);
            assert_eq!(ordered[text.items.start].name(), "a");
            assert_eq!(ordered[text.items.start + 1].name(), "c");
            assert_eq!(text.items.start, usize::from(!descending));
            let mut state = Grouping {
                groups: groups.clone(),
                ..Default::default()
            };
            state.collapsed.insert(text.label.clone());
            assert!(state.is_hidden(text.items.start));
            state.expand_item(text.items.start + 1);
            assert!(!state.is_hidden(text.items.start));
        }
    }
    #[test]
    fn combine_values_within_one_field_and_intersect_across_fields() {
        let entries = vec![
            entry("Ada", "Audio"),
            entry("Ben", "Video"),
            entry("Ian", "Audio"),
            entry("Olivia", "Text"),
            entry("Tom", "Audio"),
        ];
        let flag = AtomicBool::new(false);
        let mut filters = Filters::default();
        let names = filters.choices(SortColumn::Name, &entries, &flag);
        assert_eq!(names.len(), 3);
        filters.set(SortColumn::Name, names.into_iter().take(2).collect());
        let audio = filters
            .choices(SortColumn::Kind, &entries, &flag)
            .into_iter()
            .find(|v| v.label().as_ref() == "Audio")
            .unwrap();
        filters.set(SortColumn::Kind, [audio].into());
        let (visible, full) = filters.apply(entries.clone(), &flag);
        assert_eq!(
            visible.iter().map(|e| e.name()).collect::<Vec<_>>(),
            ["Ada", "Ian"]
        );
        assert_eq!(full.unwrap().len(), 5);
        filters.set(SortColumn::Kind, Values::new());
        assert!(!filters.active(SortColumn::Kind));
        assert_eq!(filters.apply(entries.clone(), &flag).0.len(), 4);
        filters.clear(None);
        let (all, backup) = filters.apply(entries, &flag);
        assert_eq!(all.len(), 5);
        assert!(backup.is_none());
    }
    /// As recorded from Explorer on a Wednesday, 23 December.
    #[test]
    fn dates_have_the_groups_windows_names() {
        let day = |year, month, days| search::Date { year, month, days };
        // 2026-12-23, and the days from it.
        let today = 20_810;
        assert_eq!(search::weekday(today), 3);
        let now = day(2026, 12, today);
        let label = |date: search::Date| Key::day(&date, &now).label();
        for (offset, year, month, expected) in [
            (-357, 2025, 12, Text::LongAgo),
            (-356, 2026, 1, Text::EarlierThisYear),
            (-53, 2026, 10, Text::EarlierThisYear),
            (-52, 2026, 11, Text::LastMonth),
            (-23, 2026, 11, Text::LastMonth),
            (-22, 2026, 12, Text::EarlierThisMonth),
            (-11, 2026, 12, Text::EarlierThisMonth),
            (-10, 2026, 12, Text::LastWeek),
            (-4, 2026, 12, Text::LastWeek),
            (-3, 2026, 12, Text::EarlierThisWeek),
            (-1, 2026, 12, Text::Yesterday),
            (0, 2026, 12, Text::Today),
            (1, 2026, 12, Text::Tomorrow),
            (2, 2026, 12, Text::LaterThisWeek),
            (3, 2026, 12, Text::LaterThisWeek),
            (4, 2026, 12, Text::NextWeek),
            (10, 2027, 1, Text::NextWeek),
            (11, 2027, 1, Text::InTheFuture),
        ] {
            assert_eq!(
                &*label(day(year, month, today + offset)),
                tr(expected),
                "{offset}"
            );
        }
    }

    #[test]
    fn names_beyond_latin_have_the_groups_of_their_region() {
        let check = |region: &str, names: &[(&str, &str)]| {
            let region = windows::core::HSTRING::from(region);
            let keys: Vec<_> = names
                .iter()
                .map(|(name, label)| {
                    let key = Key::name_in(name, &region);
                    assert_eq!(&*key.clone().label(), *label, "{name} in {region}");
                    key
                })
                .collect();
            assert!(keys.is_sorted(), "{region}");
            // Bounds that are not in the region's own order would mark nothing.
            assert!(initials::in_order(&region), "{region}");
        };
        check(
            "zh-SG",
            &[("高", tr(Text::PinyinGToL)), ("做", tr(Text::PinyinTToZ))],
        );
        check(
            "zh-HK",
            &[
                ("一", tr(Text::Strokes1To8)),
                ("關", tr(Text::Strokes17To24)),
            ],
        );
        check("zh-MO", &[("高", tr(Text::Other)), ("做", tr(Text::Other))]);
        check(
            "zh-CN",
            &[
                ("2 天.txt", "0 – 9"),
                ("Alpha", "A – H"),
                ("zebra", "Q – Z"),
                ("阿", tr(Text::PinyinAToF)),
                ("分", tr(Text::PinyinAToF)),
                ("高", tr(Text::PinyinGToL)),
                ("旅", tr(Text::PinyinGToL)),
                ("妈", tr(Text::PinyinMToS)),
                ("锁", tr(Text::PinyinMToS)),
                ("他", tr(Text::PinyinTToZ)),
                ("做", tr(Text::PinyinTToZ)),
                ("Яблоко", tr(Text::Other)),
            ],
        );
        check(
            "zh-TW",
            &[
                ("一月", tr(Text::Strokes1To8)),
                ("文件", tr(Text::Strokes1To8)),
                ("資料", tr(Text::Strokes9To16)),
                ("關於", tr(Text::Strokes17To24)),
            ],
        );
        check(
            "ja-JP",
            &[
                ("photo", "I – P"),
                ("あいさつ", tr(Text::Kana)),
                ("プロジェクト", tr(Text::Kana)),
                ("計画", tr(Text::Kanji)),
            ],
        );
        check(
            "ko-KR",
            &[
                ("가격", tr(Text::JamoGiyeokToNieun)),
                ("문서", tr(Text::JamoDigeutToMieum)),
                ("보고서", tr(Text::JamoBieupToSiot)),
                ("이름", tr(Text::JamoIeungToJieut)),
                ("파일", tr(Text::JamoChieutToHieut)),
            ],
        );
    }

    #[test]
    fn names_are_grouped_by_where_they_sort() {
        let region = windows::core::HSTRING::from("en-US");
        for (name, label) in [
            ("7 days.txt", "0 – 9"),
            ("Alpha", "A – H"),
            ("-dash.txt", "A – H"),
            ("huge.iso", "A – H"),
            ("image", "I – P"),
            ("Ünïcode.txt", "Q – Z"),
            ("zebra", "Q – Z"),
            ("_under.txt", tr(Text::Other)),
            ("(paren).txt", tr(Text::Other)),
            ("Яблоко.txt", tr(Text::Other)),
            ("苹果.txt", tr(Text::Other)),
        ] {
            assert_eq!(&*Key::name_in(name, &region).label(), label, "{name}");
        }
    }

    #[test]
    fn what_has_no_value_comes_after_what_has() {
        let parts = || BTreeMap::from([(Key::Missing, 0), (Key::size(Some(1)), 1)]);
        let order = |descending| {
            in_order(parts(), |key| *key == Key::Missing, descending)
                .into_iter()
                .map(|(_, part)| part)
                .collect::<Vec<_>>()
        };
        assert_eq!(order(false), [1, 0]);
        assert_eq!(order(true), [0, 1]);
    }

    #[test]
    fn size_bands_keep_empty_files_separate_from_folders() {
        assert!(Key::size(None) < Key::size(Some(0)));
        assert!(Key::size(Some(0)) < Key::size(Some(1)));
        assert!(Key::size(Some(16383)) < Key::size(Some(16384)));
    }
}
