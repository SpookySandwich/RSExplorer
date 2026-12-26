//! A single batch of Windows collation keys per textual sort field. The
//! folder remains in its original order while we read properties. We move
//! the entries once, after sorting a compact array of indices.
use super::{Entry, NaturalName, SortColumn, SortSpec, groups, resolve_status};
use std::{
    cmp::Ordering,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::SystemTime,
};
use windows::Win32::Globalization::{
    LCMAP_SORTKEY, LCMapStringEx, NORM_IGNORECASE, SORT_DIGITSASNUMBERS,
};

const FLAGS: u32 = LCMAP_SORTKEY | NORM_IGNORECASE.0 | SORT_DIGITSASNUMBERS.0;

pub(super) struct Keys {
    bytes: Vec<u8>,
    offsets: Vec<usize>,
    scratch: Vec<u16>,
    region: &'static windows::core::HSTRING,
}

impl Keys {
    pub(super) fn new(expected: usize) -> Self {
        Self::in_region(expected, crate::locale::sorting())
    }
    /// The keys sort as `NaturalName` compares, which goes by the same region.
    fn in_region(expected: usize, region: &'static windows::core::HSTRING) -> Self {
        let mut offsets = Vec::with_capacity(expected + 1);
        offsets.push(0);
        Self {
            offsets,
            bytes: Vec::with_capacity(expected.saturating_mul(32).min(8 * 1024 * 1024)),
            scratch: vec![0; 512],
            region,
        }
    }
    pub(super) fn append(&mut self, wide: &[u16]) -> bool {
        // The reference comparator treats "" as strictly less than every
        // nonempty name. Windows doesn't accept a zero-length input.
        if wide.is_empty() {
            self.offsets.push(self.bytes.len());
            return true;
        }
        let region = self.region;
        let map = |destination: Option<&mut [u16]>| unsafe {
            LCMapStringEx(
                region,
                FLAGS,
                wide,
                destination,
                None,
                None,
                Default::default(),
            )
        };
        let mut count = map(Some(&mut self.scratch));
        if count == 0 {
            let needed = map(None);
            if needed <= 0 {
                return false;
            }
            self.scratch.resize(needed as usize, 0);
            count = map(Some(&mut self.scratch));
        }
        // With LCMAP_SORTKEY both the destination length and return value
        // are byte counts. windows-rs passes the slice length as cchDest
        // even though the binding uses u16 for the destination type.
        if count <= 0 || count as usize > self.scratch.len() {
            return false;
        }
        // SAFETY: The aligned scratch slice is initialized, at least count
        // bytes long, and exclusively borrowed for the duration of the copy.
        let key = unsafe {
            std::slice::from_raw_parts(self.scratch.as_ptr().cast::<u8>(), count as usize)
        };
        self.bytes.extend_from_slice(key);
        self.offsets.push(self.bytes.len());
        true
    }
    fn finish(self) -> Text {
        Text::Packed {
            bytes: self.bytes,
            offsets: self.offsets,
        }
    }
}

enum Text {
    Packed { bytes: Vec<u8>, offsets: Vec<usize> },
    Direct(Vec<NaturalName>),
}

impl Text {
    fn collect<'a>(
        values: impl ExactSizeIterator<Item = &'a str> + Clone,
        cancel: &AtomicBool,
    ) -> Option<Self> {
        let mut keys = Keys::new(values.len());
        let mut wide = Vec::with_capacity(128);
        for value in values.clone() {
            if cancel.load(Relaxed) {
                return None;
            }
            wide.clear();
            wide.extend(value.encode_utf16());
            if !keys.append(&wide) {
                // Never mix two comparators inside one sort. Retry the entire
                // field with the same Windows comparison used for tree rows.
                return Some(Self::Direct(values.map(NaturalName::new).collect()));
            }
        }
        Some(keys.finish())
    }
    fn compare(&self, i: usize, j: usize) -> Ordering {
        match self {
            Self::Packed { bytes, offsets } => {
                let key = |n: usize| &bytes[offsets[n]..offsets[n + 1]];
                key(i).cmp(key(j))
            }
            Self::Direct(names) => names[i].cmp(&names[j]),
        }
    }
}

/// Apply the folder comparator to a subset of a stable, shared catalog.
/// Values are indexed by the original item ids, not their sorted positions.
pub(crate) fn sort_text<'a>(
    ids: &mut [usize],
    values: impl ExactSizeIterator<Item = &'a str> + Clone,
    descending: bool,
) {
    if ids.len() < 2 {
        return;
    }
    let Some(keys) = Text::collect(values, &AtomicBool::new(false)) else {
        return;
    };
    ids.sort_by(|&a, &b| {
        if descending {
            keys.compare(b, a)
        } else {
            keys.compare(a, b)
        }
    });
}

/// Compare dates to the second, including dates before 1970.
fn whole_seconds(time: SystemTime) -> i64 {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => after.as_secs() as i64,
        Err(before) => {
            let before = before.duration();
            -(before.as_secs() as i64) - i64::from(before.subsec_nanos() > 0)
        }
    }
}

fn ticks(time: SystemTime) -> i64 {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => (after.as_nanos() / 100) as i64,
        Err(before) => -((before.duration().as_nanos() / 100) as i64),
    }
}

enum Column {
    /// Nothing tells the items apart.
    Same,
    Name,
    Size,
    Status,
    Date(Vec<Option<i64>>),
    Number(Vec<Option<i128>>),
    Other(Text),
}

impl Column {
    fn read(
        entries: &[Entry],
        column: SortColumn,
        stamp: fn(SystemTime) -> i64,
        cancel: &AtomicBool,
    ) -> Option<Self> {
        use crate::shell::properties::DataType;
        let properties = groups::Property::reader(column, cancel);
        Some(match column {
            SortColumn::Name => Self::Name,
            SortColumn::Size => Self::Size,
            SortColumn::Status => Self::Status,
            SortColumn::Modified => {
                Self::Date(entries.iter().map(|e| e.modified.map(stamp)).collect())
            }
            field if field.is_date() => Self::Date(
                entries
                    .iter()
                    .map(|e| properties.date(e).map(stamp))
                    .collect(),
            ),
            field
                if field.property().is_some_and(|p| {
                    matches!(p.data_type, DataType::Unsigned | DataType::Signed)
                }) =>
            {
                Self::Number(entries.iter().map(|e| properties.number(e)).collect())
            }
            SortColumn::Kind => Self::Other(Text::collect(
                entries.iter().map(|e| e.kind.as_ref()),
                cancel,
            )?),
            _ => {
                let values = entries
                    .iter()
                    .map(|e| properties.text(e).unwrap_or_default())
                    .collect::<Vec<_>>();
                Self::Other(Text::collect(values.iter().map(String::as_str), cancel)?)
            }
        })
    }
    fn compare(&self, rows: &[Entry], i: usize, j: usize) -> Ordering {
        match self {
            Self::Same | Self::Name => Ordering::Equal,
            Self::Size => rows[i].size.cmp(&rows[j].size),
            Self::Status => rows[i].sync_state().cmp(&rows[j].sync_state()),
            Self::Date(dates) => dates[i].cmp(&dates[j]),
            Self::Number(values) => values[i].cmp(&values[j]),
            Self::Other(text) => text.compare(i, j),
        }
    }
}

/// Turn a stable list of original indices into swaps, threading each
/// displaced index through the already-ordered prefix.
fn apply_order<T>(rows: &mut [T], mut order: Vec<usize>) {
    for i in 0..order.len() {
        let mut source = order[i];
        while source < i {
            source = order[source];
        }
        order[i] = source;
        if i != source {
            rows.swap(i, source);
        }
    }
}

/// What Windows goes by where two items have the same value in a column. It turns round with the
/// column, unlike the names that decide in the end.
fn ties(column: SortColumn) -> Vec<SortSpec> {
    match column {
        SortColumn::Name => Vec::new(),
        // The one that is asked for most, and in every listing.
        SortColumn::Kind => vec![SortSpec::default()],
        _ => crate::shell::properties::tie_breakers(column.canonical())
            .into_iter()
            .filter_map(|(name, descending)| {
                let column = SortColumn::named(&name)?;
                Some(SortSpec { column, descending })
            })
            .collect(),
    }
}

pub(crate) fn sort_entries(entries: &mut [Entry], sort: SortSpec, cancel: &AtomicBool) {
    sort_prepared(entries, sort, cancel, None)
}

pub(super) fn sort_prepared(
    entries: &mut [Entry],
    sort: SortSpec,
    cancel: &AtomicBool,
    prepared: Option<Keys>,
) {
    if cancel.load(Relaxed) {
        return;
    }
    if sort.column == SortColumn::Status {
        resolve_status(entries.iter(), cancel);
    }
    if entries.len() < 2 {
        return;
    }
    let Some(column) = Column::read(entries, sort.column, whole_seconds, cancel) else {
        return;
    };
    // Avoid chasing a pointer to either file record on every comparison.
    let folders = entries.iter().map(|e| e.is_dir).collect::<Vec<_>>();
    let names = prepared
        .filter(|keys| keys.offsets.len() == entries.len() + 1)
        .map(Keys::finish)
        .or_else(|| Text::collect(entries.iter().map(|e| e.name()), cancel));
    let Some(names) = names else {
        return;
    };
    let mut order = (0..entries.len()).collect::<Vec<_>>();
    let along = |order: Ordering| {
        if sort.descending {
            order.reverse()
        } else {
            order
        }
    };
    // Text properties keep folders first. An archive turns them round with the rest.
    let archive = entries.iter().all(|entry| entry.archive().is_some());
    let folders_reverse = archive || !matches!(column, Column::Other(_));
    let named = matches!(column, Column::Name);
    let Some(ties) = ties(sort.column)
        .into_iter()
        .map(|by| {
            Some((
                Column::read(entries, by.column, whole_seconds, cancel)?,
                by.descending,
            ))
        })
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let tied = |i, j| {
        ties.iter()
            .map(|(column, descending)| {
                let order = match column {
                    Column::Name => names.compare(i, j),
                    column => column.compare(entries, i, j),
                };
                if *descending { order.reverse() } else { order }
            })
            .find(|order| order.is_ne())
            .unwrap_or(Ordering::Equal)
    };
    order.sort_by(|&i, &j| {
        let group = folders[j].cmp(&folders[i]);
        let group = if folders_reverse { along(group) } else { group };
        group
            .then_with(|| along(column.compare(entries, i, j)))
            .then_with(|| along(tied(i, j)))
            .then_with(|| {
                let name = names.compare(i, j);
                if named { along(name) } else { name }
            })
    });
    if !cancel.load(Relaxed) {
        apply_order(entries, order);
    }
}

/// The order Explorer gives search results. Folders stay first whichever way they are sorted,
/// dates count to the last digit, and where all else is the same the paths decide, always A to Z.
/// What the index of Windows found is not kept apart so, and `named` says which of it is the most
/// relevant.
pub(crate) fn sort_results(
    entries: &mut [Entry],
    order: &crate::search::Order,
    named: Option<&[bool]>,
    cancel: &AtomicBool,
) {
    if entries.len() < 2 {
        return;
    }
    let read = |by: &SortSpec| {
        Some((
            match by.column {
                SortColumn::Name => {
                    Column::Other(Text::collect(entries.iter().map(|e| e.name()), cancel)?)
                }
                column if column.canonical() == "System.Search.Rank" => named
                    .map_or(Column::Same, |named| {
                        Column::Number(named.iter().map(|&n| Some(i128::from(n))).collect())
                    }),
                column => Column::read(entries, column, ticks, cancel)?,
            },
            by.descending,
        ))
    };
    let Some(columns) = std::iter::once(&order.by)
        .chain(&order.then)
        .map(read)
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let folders = entries.iter().map(|e| e.is_dir).collect::<Vec<_>>();
    let paths = std::cell::OnceCell::new();
    let by_path = |i, j| {
        paths
            .get_or_init(|| {
                let paths: Vec<_> = entries.iter().map(|e| e.path.to_string_lossy()).collect();
                Text::collect(paths.iter().map(|path| path.as_ref()), cancel)
            })
            .as_ref()
            .map_or(Ordering::Equal, |paths| paths.compare(i, j))
    };
    let mut indices = (0..entries.len()).collect::<Vec<_>>();
    indices.sort_by(|&i, &j| {
        let apart = if named.is_some() {
            Ordering::Equal
        } else {
            folders[j].cmp(&folders[i])
        };
        apart
            .then_with(|| {
                columns
                    .iter()
                    .map(|(column, descending)| {
                        let order = column.compare(entries, i, j);
                        if *descending { order.reverse() } else { order }
                    })
                    .find(|order| order.is_ne())
                    .unwrap_or(Ordering::Equal)
            })
            .then_with(|| by_path(i, j))
    });
    if !cancel.load(Relaxed) {
        apply_order(entries, indices);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As recorded from Explorer, for files that were made within the same second.
    #[test]
    fn results_keep_folders_first_and_end_with_the_path() {
        use crate::search::Order;
        use std::time::Duration;
        let at = |ms| Some(SystemTime::UNIX_EPOCH + Duration::from_millis(ms));
        let row = |path: &str, folder, size: u64, ms| {
            crate::listing::Record::file(
                format!(r"C:\q\{path}").into(),
                folder,
                (!folder).then_some(size),
                at(ms),
                false,
            )
        };
        let mut rows = vec![
            row("report.txt", false, 1, 10),
            row(r"sub\deeper", true, 0, 41),
            row(r"report folder\inner.txt", false, 1, 67),
            row("sub", true, 0, 66),
            row("report final.txt", false, 9, 20),
            row("name.txt", false, 5, 77),
        ];
        let mut names = |by, descending, then: Vec<SortSpec>| {
            let by = SortSpec {
                column: by,
                descending,
            };
            let order = Order {
                by,
                then,
                indexed: None,
            };
            sort_results(&mut rows, &order, None, &false.into());
            rows.iter()
                .map(|row| row.name().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(SortColumn::Modified, true, vec![]),
            [
                "sub",
                "deeper",
                "name.txt",
                "inner.txt",
                "report final.txt",
                "report.txt"
            ]
        );
        assert_eq!(
            names(SortColumn::Size, true, vec![]),
            [
                "sub",
                "deeper",
                "report final.txt",
                "name.txt",
                "inner.txt",
                "report.txt"
            ]
        );
        assert_eq!(
            names(SortColumn::Name, true, vec![]),
            [
                "sub",
                "deeper",
                "report.txt",
                "report final.txt",
                "name.txt",
                "inner.txt"
            ]
        );
    }

    #[test]
    fn packed_collation_matches_windows_comparisons() {
        let mut strings = [
            "",
            "a",
            "A",
            "a ",
            "Z",
            "a10",
            "a2",
            "A002",
            "02",
            "2",
            "-",
            "a_b",
            "a-b",
            "ab",
            "日本語2",
            "日本語10",
            "𠮷",
            "Α",
            "α",
            "Я",
            "ß",
            "œ",
            "ẞ",
            "İ",
            "ı",
            "Å",
            "Ångström",
            "ångström",
            "é",
            "e\u{301}",
            "纸 ３",
            "纸 11",
            "file.0",
            "file10.txt",
            "file2.txt",
            "🚗 03",
            "🐈",
            "Ⅷ",
            "'a",
            "نص ٢",
            "01.99",
            "٠١",
            "カ",
            "か",
            "ﾀ",
            "０",
            "字",
            "한글",
            "🏳️‍🌈",
            " Résumé",
        ]
        .map(String::from)
        .to_vec();
        strings.push("章".repeat(3000));
        strings.extend((0..103).map(|i| format!("Document {i:03}.TXT")));
        let keys = Text::collect(strings.iter().map(String::as_str), &false.into()).unwrap();
        assert!(matches!(keys, Text::Packed { .. }));
        for (i, left) in strings.iter().enumerate() {
            for (j, right) in strings.iter().enumerate() {
                assert_eq!(
                    keys.compare(i, j),
                    NaturalName::new(left).cmp(&NaturalName::new(right)),
                    "{left:?} vs {right:?}"
                );
            }
        }
    }
    /// Names in China go by their sound, after digits and Latin letters. Keys and comparison agree.
    #[test]
    fn names_sort_as_their_region_does() {
        use windows::core::HSTRING;
        let order = |region: &str, names: &[&str]| {
            let region: &'static HSTRING = Box::leak(Box::new(HSTRING::from(region)));
            let mut keys = Keys::in_region(names.len(), region);
            for name in names {
                assert!(keys.append(&name.encode_utf16().collect::<Vec<_>>()));
            }
            let keys = keys.finish();
            let mut ids: Vec<_> = (0..names.len()).collect();
            ids.sort_by(|&a, &b| keys.compare(a, b));
            assert!(ids.is_sorted_by(|&a, &b| {
                NaturalName::new(names[a])
                    .cmp_in(&NaturalName::new(names[b]), region)
                    .is_le()
            }));
            ids.into_iter()
                .map(|id| names[id].to_owned())
                .collect::<Vec<_>>()
        };
        let mixed = [
            "照片",
            "报告 10",
            "zebra",
            "项目",
            "2 天",
            "会议",
            "Alpha",
            "报告 9",
            "快速",
        ];
        assert_eq!(
            order("zh-CN", &mixed),
            [
                "2 天",
                "Alpha",
                "zebra",
                "报告 9",
                "报告 10",
                "会议",
                "快速",
                "项目",
                "照片"
            ]
        );
        // One stroke, four, eight and thirteen.
        assert_eq!(
            order("zh-TW", &["資料", "文件", "一月", "表格"]),
            ["一月", "文件", "表格", "資料"]
        );
        let latin = [
            "file 10", "Über", "_x", "file 9", "-draft", "zoo", "7", "File 9b",
        ];
        assert_eq!(order("en-US", &latin), order("", &latin));
    }
    #[test]
    fn an_archive_turns_its_folders_round_with_the_rest() {
        use super::super::Record;
        use std::{path::Path, sync::Arc};
        let archive: Arc<Path> = Path::new(r"C:\pack.zip").into();
        let entry = |name: &str, folder: bool, member: bool| {
            let path = archive.join(name);
            if member {
                Record::member(archive.clone(), path, folder, None, None, Vec::new())
            } else {
                Record::file(path, folder, None, None, false)
            }
        };
        let order = |column, member| {
            let mut entries = [
                entry("one.txt", false, member),
                entry("two.txt", false, member),
                entry("Folder", true, member),
            ];
            let sort = SortSpec {
                column,
                descending: true,
            };
            sort_entries(&mut entries, sort, &AtomicBool::new(false));
            entries.map(|entry| entry.name().to_owned())
        };
        assert_eq!(
            order(SortColumn::Kind, true),
            ["two.txt", "one.txt", "Folder"]
        );
        assert_eq!(
            order(SortColumn::Kind, false),
            ["Folder", "two.txt", "one.txt"]
        );
        // Names that tie on a column only archives have stay in order.
        assert_eq!(
            order(SortColumn::Folder, true),
            ["one.txt", "two.txt", "Folder"]
        );
    }

    /// As recorded from Explorer, for files none of which has an author, a tag or a title.
    #[test]
    fn items_that_tie_go_by_what_windows_says_and_then_by_name() {
        use std::time::Duration;
        let order = |column, descending| {
            let entry = |name: &str, folder, day: u64| {
                let when = SystemTime::UNIX_EPOCH + Duration::from_secs(day * 86_400);
                crate::listing::Record::file(
                    format!(r"C:\rsexplorer-none\{name}").into(),
                    folder,
                    None,
                    Some(when),
                    false,
                )
            };
            let mut entries = [
                entry("a.txt", false, 1),
                entry("c.txt", false, 9),
                entry("b.txt", false, 5),
                entry("Old", true, 2),
                entry("New", true, 8),
            ];
            let sort = SortSpec { column, descending };
            sort_entries(&mut entries, sort, &AtomicBool::new(false));
            entries.map(|entry| entry.name().to_owned())
        };
        let names = ["New", "Old", "a.txt", "b.txt", "c.txt"];
        for column in [SortColumn::Tags, SortColumn::Title] {
            assert_eq!(order(column, false), names);
            assert_eq!(order(column, true), names);
        }
        let newest = ["New", "Old", "c.txt", "b.txt", "a.txt"];
        assert_eq!(order(SortColumn::Authors, false), newest);
        let oldest = ["Old", "New", "a.txt", "b.txt", "c.txt"];
        assert_eq!(order(SortColumn::Authors, true), oldest);
    }

    #[test]
    fn stable_permutation_preserves_duplicates_and_never_loses_an_item() {
        for n in 0..129 {
            let mut items = (0..n).map(|i| ((i * 13837) % 17, i)).collect::<Vec<_>>();
            let mut expected = items.clone();
            expected.sort_by_key(|p| p.0);
            let mut order = (0..n).collect::<Vec<_>>();
            order.sort_by_key(|&i| items[i].0);
            apply_order(&mut items, order);
            assert_eq!(items, expected);
        }
    }
}
