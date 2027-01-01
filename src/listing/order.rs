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
