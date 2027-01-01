use crate::locale::{Text, tr};
use crate::shell::windows_error;
use ::windows::Win32::Foundation::{
    ERROR_CANCELLED, ERROR_FILENAME_EXCED_RANGE, ERROR_NO_UNICODE_TRANSLATION, ERROR_NOT_SUPPORTED,
    ERROR_PATH_NOT_FOUND,
};
mod aqs;
mod highlight;
mod names;
#[cfg(test)]
mod windows;
mod words;
use crate::listing::directory::{Reader, Row};
use crate::listing::zip::Zip;
pub(crate) use crate::shell::kind::Kind;
use crate::shell::kind::Kinds;
use crate::shell::{commands::Action, filter};
pub(crate) use highlight::Highlights;
use names::Names;
use rsexplorer_index::Folders;
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use ::windows::Win32::Globalization::{
    U_BUFFER_OVERFLOW_ERROR, U_FOLD_CASE_DEFAULT, UErrorCode, u_strFoldCase,
};
use ::windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM,
};

use crate::listing::{self, Entry, SortSpec};

/// What results are sorted by, and by what where that is the same.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Order {
    pub(crate) by: SortSpec,
    pub(crate) then: Vec<SortSpec>,
    /// The words asked for, when the index of Windows found the results. Those with the words in
    /// their names are the more relevant, and folders are not kept apart.
    pub(crate) indexed: Option<String>,
}

impl Order {
    pub(crate) fn arrange(&self, entries: &mut [Entry], cancel: &AtomicBool) {
        let named = self.indexed.as_ref().map(|query| {
            named(entries, query, cancel).unwrap_or_else(|_| vec![false; entries.len()])
        });
        listing::sort_results(entries, self, named.as_deref(), cancel);
    }
}

/// Which of the results are found by their names alone.
fn named(entries: &[Entry], query: &str, cancel: &AtomicBool) -> io::Result<Vec<bool>> {
    let _apartment = crate::shell::Apartment::ole().map_err(io::Error::other)?;
    let breaker = breaker()?;
    let rule = aqs::Rule::compile(query, &breaker, cancel)?;
    let filters = Filters::default();
    Ok(entries
        .iter()
        .map(|entry| {
            let name: Vec<u16> = entry.name().encode_utf16().collect();
            rule.matches_member(entry, &name, filters, cancel, &breaker, &|| None)
        })
        .collect())
}

/// Whether a search here also asks the index of Windows, which knows the text and the properties of
/// files. Home and Gallery have nothing else to ask. A folder that only has indexed ones below it is
/// looked through without it, as in Explorer, and so is This PC.
pub(crate) fn asks_index(root: &Path, source: &listing::Source) -> bool {
    [listing::HOME_PLACE, listing::GALLERY_PLACE]
        .iter()
        .any(|place| root == Path::new(place))
        || *source == listing::Source::Disk
            && root.is_absolute()
            && crate::page::index::includes(root)
}

#[derive(Debug, Default)]
pub(crate) struct Results {
    pub(crate) entries: Vec<Entry>,
    /// The search was for names, and there may be more that only the files themselves can tell of.
    partial: bool,
}

/// A path as it is the same for every spelling of it. The index of Windows can have another one than
/// the folder.
fn in_any_case(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}
impl Results {
    fn push(&mut self, entry: Entry, filters: Filters, now: SystemTime, live: Option<&Live>) {
        if !filters.keeps(&entry, now) {
            return;
        }
        if let Some(live) = live {
            live.add(entry.clone());
        }
        self.entries.push(entry);
    }

    /// Adds what `find` finds and is not here yet. What it found before it failed stays.
    fn add(
        &mut self,
        live: Option<&Live>,
        find: impl FnOnce(&mut dyn FnMut(Entry)) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut known: HashSet<String> = self
            .entries
            .iter()
            .map(|entry| in_any_case(&entry.path))
            .collect();
        find(&mut |entry| {
            if known.insert(in_any_case(&entry.path)) {
                if let Some(live) = live {
                    live.add(entry.clone());
                }
                self.entries.push(entry);
            }
        })
    }
}
/// The matches a running search has found so far. Explorer fills its results page while it is
/// still walking the tree, so a long search shows what it has found instead of nothing.
#[derive(Default)]
pub(crate) struct Live {
    found: Mutex<Vec<Entry>>,
    /// How to show them, once that is settled. It is before anything is found.
    pub(crate) shown: Mutex<Option<crate::app::Shown>>,
}

impl Live {
    /// Every match found since this was last called, in the order they were found.
    pub(crate) fn take(&self) -> Vec<Entry> {
        let mut found = self.found.lock().unwrap_or_else(|held| held.into_inner());
        std::mem::take(&mut found)
    }

    fn add(&self, entry: Entry) {
        let mut found = self.found.lock().unwrap_or_else(|held| held.into_inner());
        found.push(entry);
    }
}

/// What Explorer's Search options narrow a search to: a span of dates, a kind of item, a band of
/// sizes, and how far into the tree the words are looked for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Filters {
    pub(crate) date: Option<DateSpan>,
    pub(crate) kind: Option<Kind>,
    pub(crate) size: Option<SizeBand>,
    /// Explorer's "All subfolders": the words are looked for in the tree below the folder.
    /// Unticked, only the folder's own items are searched.
    pub(crate) subfolders: bool,
    /// Explorer's "System files".
    pub(crate) system: bool,
    /// Explorer's "Zipped (compressed) folders": what is inside an archive is searched too.
    pub(crate) archives: bool,
    /// Explorer's "File contents": a file whose own text holds the words matches too.
    pub(crate) contents: bool,
}

impl Default for Filters {
    /// A search starts as Explorer's does: over all subfolders, on names alone.
    fn default() -> Self {
        Self {
            date: None,
            kind: None,
            size: None,
            subfolders: true,
            system: true,
            archives: false,
            contents: false,
        }
    }
}

type Choice = fn(&mut Filters) -> &mut bool;

/// The Search options that Explorer remembers, each a number under its Search key. The Search
/// page of Folder Options shows the same ones.
const REMEMBERED: [(&str, &str, u32, Choice); 3] = [
    ("Preferences", "SystemFolders", 1, |f| &mut f.system),
    ("Preferences", "ArchivedFiles", 1, |f| &mut f.archives),
    // This one says to search names only, so it is 0 while contents are searched.
    (
        r"PrimaryProperties\UnindexedLocations",
        "SearchOnly",
        0,
        |f| &mut f.contents,
    ),
];
const EXPLORER_SEARCH: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Search";

impl Filters {
    /// What a new search starts with: the options as they were last left, here or in Explorer.
    pub(crate) fn remembered() -> Self {
        use winreg::{RegKey, enums::HKEY_CURRENT_USER};
        let mut filters = Self::default();
        // A capture must look the same whatever the user has chosen.
        if crate::shell::capture::active() {
            return filters;
        }
        let user = RegKey::predef(HKEY_CURRENT_USER);
        for (key, name, on, option) in REMEMBERED {
            if let Ok(value) = user
                .open_subkey(format!(r"{EXPLORER_SEARCH}\{key}"))
                .and_then(|key| key.get_value::<u32, _>(name))
            {
                *option(&mut filters) = value == on;
            }
        }
        filters
    }

    /// Remembers the options that differ from `before`.
    pub(crate) fn remember(mut self, mut before: Self) {
        use winreg::{RegKey, enums::HKEY_CURRENT_USER};
        if crate::shell::capture::active() {
            return;
        }
        let user = RegKey::predef(HKEY_CURRENT_USER);
        for (key, name, on, option) in REMEMBERED {
            let chosen = *option(&mut self);
            if chosen != *option(&mut before) {
                let value = if chosen { on } else { 1 - on };
                let saved = user
                    .create_subkey(format!(r"{EXPLORER_SEARCH}\{key}"))
                    .and_then(|(key, _)| key.set_value(name, &value));
                if let Err(error) = saved {
                    crate::log::line(format_args!("could not remember a search option: {error}"));
                }
            }
        }
    }

    fn accepts_kind(self, name: &[u16], directory: bool) -> bool {
        self.kind
            .is_none_or(|kind| Kinds::for_name(name, directory).intersects(kind.mask()))
    }
    /// Whether an entry the words match is also of the size and the date asked for.
    fn keeps(&self, entry: &Entry, now: SystemTime) -> bool {
        if let Some(band) = self.size
            && !band.holds(entry.size)
        {
            return false;
        }
        if let Some(span) = self.date
            && !entry
                .modified
                .is_some_and(|modified| span.holds(modified, now))
        {
            return false;
        }
        true
    }
}

/// One of the spans Explorer's Date modified list offers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum DateSpan {
    Today,
    Yesterday,
    ThisWeek,
    LastWeek,
    ThisMonth,
    LastMonth,
    ThisYear,
    LastYear,
}

impl DateSpan {
    /// The first and the last day it holds, counted from 1970.
    fn days(self, now: &Date) -> (i64, i64) {
        let week = now.days - weekday(now.days);
        let month = |year, month| {
            let (after, next) = if month == 12 {
                (year + 1, 1)
            } else {
                (year, month + 1)
            };
            let last = days_from_civil(after, next, 1) - 1;
            (days_from_civil(year, month, 1), last)
        };
        let year = |year| {
            let last = days_from_civil(year + 1, 1, 1) - 1;
            (days_from_civil(year, 1, 1), last)
        };
        match self {
            Self::Today => (now.days, now.days),
            Self::Yesterday => (now.days - 1, now.days - 1),
            Self::ThisWeek => (week, now.days),
            Self::LastWeek => (week - 7, week - 1),
            Self::ThisMonth => month(now.year, now.month),
            Self::LastMonth if now.month == 1 => month(now.year - 1, 12),
            Self::LastMonth => month(now.year, now.month - 1),
            Self::ThisYear => year(now.year),
            Self::LastYear => year(now.year - 1),
        }
    }

    fn holds(self, modified: SystemTime, now: SystemTime) -> bool {
        let (Some(modified), Some(now)) = (local_date(modified), local_date(now)) else {
            return false;
        };
        let (first, last) = self.days(&now);
        (first..=last).contains(&modified.days)
    }
}
/// One of the size bands Explorer's Size list offers, in the kilobytes Windows' index counts in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SizeBand {
    Empty,
    Tiny,
    Small,
    Medium,
    Large,
    Huge,
    Gigantic,
}

impl SizeBand {
    pub const ALL: [Self; 7] = [
        Self::Empty,
        Self::Tiny,
        Self::Small,
        Self::Medium,
        Self::Large,
        Self::Huge,
        Self::Gigantic,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Empty => tr(Text::SizeEmpty),
            Self::Tiny => tr(Text::SizeTiny),
            Self::Small => tr(Text::SizeSmall),
            Self::Medium => tr(Text::SizeMedium),
            Self::Large => tr(Text::SizeLarge),
            Self::Huge => tr(Text::SizeHuge),
            Self::Gigantic => tr(Text::SizeGigantic),
        }
    }
    /// The most bytes in each band but the last, which has no end.
    const MOST: [u64; 6] = [0, 16 << 10, 1 << 20, 128 << 20, 1 << 30, 4 << 30];

    pub fn for_bytes(n: u64) -> Self {
        Self::ALL[Self::MOST.partition_point(|&most| most < n)]
    }
    /// The fewest and the most bytes in this band.
    fn bytes(self) -> (u64, u64) {
        let band = self as usize;
        let least = band.checked_sub(1).map_or(0, |below| Self::MOST[below] + 1);
        (least, Self::MOST.get(band).copied().unwrap_or(u64::MAX))
    }
    fn holds(self, size: Option<u64>) -> bool {
        size.map(Self::for_bytes) == Some(self)
    }
}
/// Searches a folder and all below it by names, properties and contents, as `filters` say. Hidden and
/// system entries are pruned when `show_hidden` is false. A matching directory reparse point can
/// appear in the results, with its subtree skipped. An explicitly selected root is opened as given,
/// and root access errors are returned directly.
///
/// Every match is returned, in the requested listing order. Call from a worker: cancellation is
/// cooperative between filesystem calls and before returning the sorted batch. Each match is
/// also handed to `live` as it is found, so the screen can draw the results while the tree is
/// still being walked.
pub(crate) fn find(
    place: (&Path, &listing::Source),
    query: &str,
    order: &Order,
    show_hidden: bool,
    cancel: &AtomicBool,
    live: Option<&Live>,
    filters: Filters,
) -> io::Result<Results> {
    let index = names::index();
    let search = Search {
        names: index.as_ref().map(|index| index as &Names),
        query: query.trim(),
        visibility: listing::Visibility::new(show_hidden),
        cancel,
        filters,
    };
    search.run(place, order, live)
}

/// How far a search goes for a match.
#[derive(Clone, Copy, PartialEq)]
enum Reach {
    /// Names, kinds, dates and sizes: what a folder says of what is in it.
    Folders,
    /// What only the files themselves say, too.
    Files,
}

/// What is looked for, wherever that is.
struct Search<'a> {
    names: Option<&'a Names>,
    query: &'a str,
    visibility: listing::Visibility,
    cancel: &'a AtomicBool,
    filters: Filters,
}

impl Search<'_> {
    fn run(
        &self,
        (root, source): (&Path, &listing::Source),
        order: &Order,
        live: Option<&Live>,
    ) -> io::Result<Results> {
        let cancel = self.cancel;
        check_cancel(cancel)?;
        if self.query.is_empty() {
            return Ok(Results::default());
        }
        let look = |reach: Reach, live: Option<&Live>| self.walk((root, source), reach, live);
        let mut results = if root.to_str() == Some(crate::places_tree::THIS_PC_PLACE) {
            self.drives(source, live)?
        } else if order.indexed.is_none() {
            look(Reach::Files, live)?
        } else if root.is_absolute() {
            self.with_windows(&look, |each| self.ask_windows(root, each), live)?
        } else {
            self.collection(root, live)?
        };
        check_cancel(cancel)?;
        order.arrange(&mut results.entries, cancel);
        check_cancel(cancel)?;
        Ok(results)
    }

    /// Every drive at once, so that a slow one does not hold up the others.
    fn drives(&self, source: &listing::Source, live: Option<&Live>) -> io::Result<Results> {
        let drives = listing::drives();
        let mut all = Results::default();
        std::thread::scope(|threads| {
            let running: Vec<_> = drives
                .iter()
                .map(|drive| threads.spawn(|| self.walk((drive, source), Reach::Files, live)))
                .collect();
            for found in running {
                // A drive that cannot be read has nothing to show.
                if let Ok(Ok(found)) = found.join() {
                    all.entries.extend(found.entries);
                }
            }
        });
        Ok(all)
    }

    /// A folder that Windows has indexed. Names, kinds, dates and sizes are found as anywhere else,
    /// and shown at once. The index of Windows then adds the files whose text or properties match.
    /// It can hold only a part of the folder or nothing, and takes nothing away.
    fn with_windows(
        &self,
        look: &dyn Fn(Reach, Option<&Live>) -> io::Result<Results>,
        windows: impl FnOnce(&mut dyn FnMut(Entry)) -> io::Result<()>,
        live: Option<&Live>,
    ) -> io::Result<Results> {
        let mut results = look(Reach::Folders, live)?;
        let asked = results.add(live, windows);
        check_cancel(self.cancel)?;
        if asked.is_err() && results.partial {
            // That index can be switched off. The files are still there.
            let all = look(Reach::Files, None)?.entries;
            results.add(live, |each| {
                all.into_iter().for_each(each);
                Ok(())
            })?;
        }
        Ok(results)
    }

    /// Home or Gallery, which are no folders on a drive.
    fn collection(&self, root: &Path, live: Option<&Live>) -> io::Result<Results> {
        let mut results = Results::default();
        let asked = results.add(live, |each| self.ask_windows(root, each));
        check_cancel(self.cancel)?;
        if root == Path::new(listing::HOME_PLACE) {
            // What Home itself shows counts too, wherever it is.
            shown_at_home(self.query, self.cancel, live, self.filters, &mut results)?;
        } else {
            asked?;
        }
        Ok(results)
    }

    /// Looks through a folder and all below it, on the disk or inside an archive.
    fn walk(
        &self,
        (root, source): (&Path, &listing::Source),
        reach: Reach,
        live: Option<&Live>,
    ) -> io::Result<Results> {
        let cancel = self.cancel;
        // The word breaker, the text filters and the archives of Windows all need this.
        let _apartment = crate::shell::Apartment::ole().map_err(io::Error::other)?;
        let mut results = Results::default();
        let mut filters = self.filters;
        let breaker = breaker()?;
        let mut rule = aqs::Rule::compile(self.query, &breaker, cancel)?;
        if reach == Reach::Folders {
            results.partial = rule.asks_files(filters.contents);
            rule = rule.of_folders();
            filters.contents = false;
        }
        let test = Test {
            rule,
            breaker,
            filters,
            visibility: self.visibility,
            now: SystemTime::now(),
            cancel,
            live,
        };
        let mut buffers = Buffers::default();
        let mut directories: Vec<Directory> = Vec::new();
        // An archive can take longer than all the folders around it. Leave them for last.
        let mut archives = Vec::new();
        let wanted = names::wanted(&test.rule, filters, test.now);
        let known = |folder: &Path| {
            let folders = filters
                .subfolders
                .then(|| names::folders(self.names?, folder, &wanted, cancel))??;
            Some((Rc::new(folders), Folders::SEARCHED))
        };
        match source {
            listing::Source::Disk => {
                let directory = listing::exact_directory_path(root)?;
                check_cancel(cancel)?;
                if !fs::metadata(directory.as_ref())?.is_dir() {
                    return Err(io::Error::from(io::ErrorKind::NotADirectory));
                }
                directories.push(Directory {
                    reader: Reader::open(directory.as_ref(), 0)?,
                    known: known(directory.as_ref()),
                });
            }
            listing::Source::Libraries
            | listing::Source::Library(_)
            | listing::Source::Desktop(_) => {
                let roots = source.search_roots();
                for path in roots.iter() {
                    check_cancel(cancel)?;
                    if filters.subfolders
                        && roots.iter().any(|base| {
                            !listing::paths::same_path(base, path)
                                && listing::paths::within(path, base)
                        })
                    {
                        continue;
                    }
                    if let Ok(reader) = Reader::open(path, directories.len()) {
                        directories.push(Directory {
                            reader,
                            known: known(path),
                        });
                    }
                }
            }
            listing::Source::Archive(archive) => {
                test.archive(archive, root, &mut buffers, &mut results)?;
            }
        }
        // Depth first. The parent cursor resumes after its child. Both local
        // batches and provider enumeration supply names and inline metadata.
        while let Some(directory) = directories.last_mut() {
            check_cancel(cancel)?;
            let item = directory.reader.next();
            check_cancel(cancel)?;
            // A folder that cannot be read to its end is left with what it gave.
            let Ok(Some(item)) = item else {
                directories.pop();
                continue;
            };
            let attributes = item.attributes;
            if matches!(item.name, [46] | [46, 46]) || !test.shows(attributes) {
                continue;
            }
            let is_dir = attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
            let kept = filters.kind.is_none()
                || filters.accepts_kind(fold_case(item.name, &mut buffers.folded)?, is_dir);
            if kept
                && let Some(entry) =
                    test.rule
                        .matched(&item, is_dir, filters, cancel, &test.breaker)
            {
                results.push(entry, filters, test.now, live);
            }
            if !filters.subfolders {
                continue;
            }
            if !is_dir {
                // Looking inside would download a file that is only in the cloud.
                if filters.archives && !crate::shell::content::placeholder(attributes) {
                    let path = item.path();
                    if Action::handles_archive(&path) {
                        archives.push(path);
                    }
                }
                continue;
            }
            if attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
                continue;
            }
            let known = match &directory.known {
                None => None,
                Some((folders, at)) => {
                    match folders.inside(*at, &OsString::from_wide(item.name)) {
                        Some(inside) => Some((folders.clone(), inside)),
                        // The index has nothing in it.
                        None => continue,
                    }
                }
            };
            let path = item.path();
            let reader = listing::exact_directory_path(&path)
                .and_then(|path| Reader::open(path.as_ref(), directories.len()));
            check_cancel(cancel)?;
            if let Ok(reader) = reader {
                directories.push(Directory { reader, known });
            }
        }
        drop(directories);
        // Like Explorer, look into the archives in a folder but not into archives in those.
        for path in archives {
            check_cancel(cancel)?;
            // One that is broken has nothing to show.
            let _ = test.archive(&path, &path, &mut buffers, &mut results);
        }
        check_cancel(cancel)?;
        Ok(results)
    }

    /// Hands over what the index of Windows finds, which looks in everything it knows of a file. An
    /// unavailable Gallery collection must never silently expand to the entire computer.
    fn ask_windows(&self, root: &Path, each: &mut dyn FnMut(Entry)) -> io::Result<()> {
        use crate::page::index::{self, Query};
        let (cancel, filters, now) = (self.cancel, self.filters, SystemTime::now());
        let gallery = root == Path::new(listing::GALLERY_PLACE);
        let roots = if gallery {
            let roots = crate::gallery::collection_roots();
            if roots.is_empty() {
                return Err(io::Error::other(windows_error(
                    ERROR_PATH_NOT_FOUND,
                    "No Gallery folders are available",
                )));
            }
            roots
        } else if root.is_absolute() {
            vec![root.to_owned()]
        } else {
            Vec::new()
        };
        let options = Query {
            roots: &roots,
            media: gallery,
            subfolders: filters.subfolders,
            advanced: Some(self.query),
            ..Default::default()
        };
        let mut buffer = Vec::new();
        let mut folded = Vec::new();
        let mut failure = None;
        let asked = index::query(options, cancel, |row| {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            if !self.visibility.shows_attributes(row.attributes)
                || !filters.system && row.attributes & FILE_ATTRIBUTE_SYSTEM.0 != 0
            {
                return true;
            }
            let Some(name) = row.path.file_name() else {
                return true;
            };
            let is_dir = row.attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
            if filters.kind.is_some() {
                buffer.clear();
                buffer.extend(name.encode_wide());
                match fold_case(&buffer, &mut folded) {
                    Ok(value) if filters.accepts_kind(value, is_dir) => {}
                    Ok(_) => return true,
                    Err(e) => {
                        failure = Some(e);
                        return false;
                    }
                }
            }
            let entry = listing::Record::file(
                row.path,
                is_dir,
                row.size.filter(|_| !is_dir),
                row.modified,
                false,
            );
            if filters.keeps(&entry, now) {
                each(entry);
            }
            true
        });
        match failure {
            Some(error) => Err(error),
            None => asked.map_err(io::Error::other),
        }
    }
}

/// A folder that is being read, and what the index knows of the folders in it: which can hold a
/// match, and its own place among them. Without that, any can.
struct Directory {
    reader: Reader,
    known: Option<(Rc<Folders>, usize)>,
}
#[derive(Default)]
struct Buffers {
    name: Vec<u16>,
    folded: Vec<u16>,
}

/// What a search asks of each item, on the disk or inside an archive.
struct Test<'a> {
    rule: aqs::Rule<'a>,
    breaker: words::Breaker,
    filters: Filters,
    visibility: listing::Visibility,
    now: SystemTime,
    cancel: &'a AtomicBool,
    live: Option<&'a Live>,
}

impl Test<'_> {
    fn shows(&self, attributes: u32) -> bool {
        self.visibility.shows_attributes(attributes)
            && (self.filters.system || attributes & FILE_ATTRIBUTE_SYSTEM.0 == 0)
    }

    /// Adds a member of an archive if it matches. `entry` is only made for one that might, and
    /// `text` only reads one whose name does not.
    fn member(
        &self,
        name: &str,
        is_dir: bool,
        entry: impl FnOnce() -> Entry,
        text: &dyn Fn() -> Option<Vec<u16>>,
        buffers: &mut Buffers,
        results: &mut Results,
    ) -> io::Result<()> {
        buffers.name.clear();
        buffers.name.extend(name.encode_utf16());
        if self.filters.kind.is_some()
            && !self
                .filters
                .accepts_kind(fold_case(&buffers.name, &mut buffers.folded)?, is_dir)
        {
            return Ok(());
        }
        // Most names of an archive are ruled out before anything is made of them.
        if self.rule.is_words()
            && !self.filters.contents
            && !self.rule.matches_name(&buffers.name, &self.breaker)
        {
            return Ok(());
        }
        let entry = entry();
        if self.rule.matches_member(
            &entry,
            &buffers.name,
            self.filters,
            self.cancel,
            &self.breaker,
            text,
        ) {
            results.push(entry, self.filters, self.now, self.live);
        }
        Ok(())
    }

    /// Searches `folder` of an archive, which is the archive itself for all of it.
    fn archive(
        &self,
        archive: &Path,
        folder: &Path,
        buffers: &mut Buffers,
        results: &mut Results,
    ) -> io::Result<()> {
        let zip = archive
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
        if zip && self.zip(archive, folder, buffers, results)? {
            return Ok(());
        }
        // Ask Windows for names and metadata. Looking for a name or applying a size filter
        // must never extract members (including password-protected ones).
        let source = listing::Source::Archive(archive.to_owned());
        let mut folders = vec![folder.to_owned()];
        while let Some(parent) = folders.pop() {
            let entries = match source.children(&parent, self.visibility, self.cancel) {
                Ok(rows) => rows,
                Err(e) if parent == folder => return Err(e),
                Err(_) => {
                    check_cancel(self.cancel)?;
                    continue;
                }
            };
            for entry in entries {
                check_cancel(self.cancel)?;
                if self.filters.subfolders && entry.is_dir {
                    folders.push(entry.path.clone());
                }
                let name = entry.name().to_owned();
                self.member(&name, entry.is_dir, || entry, &|| None, buffers, results)?;
            }
        }
        Ok(())
    }

    /// False if Windows has to read this one.
    fn zip(
        &self,
        archive: &Path,
        folder: &Path,
        buffers: &mut Buffers,
        results: &mut Results,
    ) -> io::Result<bool> {
        let Ok(inside) = folder.strip_prefix(archive) else {
            return Ok(false);
        };
        let zip = match Zip::open(archive, self.cancel) {
            Ok(Some(zip)) => zip,
            Ok(None) => return Ok(false),
            Err(_) => {
                check_cancel(self.cancel)?;
                return Ok(false);
            }
        };
        if !inside.as_os_str().is_empty()
            && !zip
                .members()
                .iter()
                .any(|member| member.is_dir && Path::new(&member.path) == inside)
        {
            return Ok(false);
        }
        let root = Arc::<Path>::from(archive);
        for (count, member) in zip.members().iter().enumerate() {
            if count.is_multiple_of(256) {
                check_cancel(self.cancel)?;
            }
            let Ok(below) = Path::new(&member.path).strip_prefix(inside) else {
                continue;
            };
            let depth = below.components().take(2).count();
            if depth == 0 || depth > 1 && !self.filters.subfolders {
                continue;
            }
            let text = || {
                if self.cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let path = || archive.join(&member.path);
                match zip.read(member, MEMBER_LIMIT) {
                    Some(bytes) => filter::text_of(member.name().as_ref(), &bytes, self.cancel)
                        .unwrap_or_else(|| filter::text(&path(), self.cancel)),
                    None => filter::text(&path(), self.cancel),
                }
            };
            self.member(
                member.name(),
                member.is_dir,
                || member.entry(&root),
                &text,
                buffers,
                results,
            )?;
        }
        Ok(true)
    }
}

/// Adds the items on Home that the words fit, by name or by what Windows knows of the file.
fn shown_at_home(
    query: &str,
    cancel: &AtomicBool,
    live: Option<&Live>,
    filters: Filters,
    results: &mut Results,
) -> io::Result<()> {
    let now = SystemTime::now();
    let _apartment = crate::shell::Apartment::ole().map_err(io::Error::other)?;
    let breaker = breaker()?;
    let rule = aqs::Rule::compile(query, &breaker, cancel)?;
    let known = Filters {
        contents: true,
        ..Filters::default()
    };
    for entry in crate::home::entries() {
        check_cancel(cancel)?;
        if results
            .entries
            .iter()
            .any(|found| listing::paths::same_path(&found.path, &entry.path))
        {
            continue;
        }
        let name: Vec<u16> = entry.name().encode_utf16().collect();
        let mut folded = Vec::new();
        // Of an item that is gone from the disk, where it was is all there is left to know.
        let place: Vec<u16> = entry.path.to_string_lossy().encode_utf16().collect();
        let fits = |text| rule.matches_member(&entry, text, known, cancel, &breaker, &|| None);
        if filters.accepts_kind(fold_case(&name, &mut folded)?, entry.is_dir)
            && (fits(&name) || fits(&place))
        {
            results.push(entry, filters, now, live);
        }
    }
    Ok(())
}

/// Iterative wildcard match, including names without an extension for *.*.
fn wildcard(name: &[u16], pattern: &[u16]) -> bool {
    const STAR: u16 = b'*' as u16;
    const QUESTION: u16 = b'?' as u16;
    if pattern == [STAR, b'.' as u16, STAR] {
        return true;
    }
    let (mut i, mut j, mut star) = (0, 0, None::<(usize, usize)>);
    while i < name.len() {
        match pattern.get(j).copied() {
            Some(STAR) => {
                j += 1;
                star = Some((j, i));
            }
            Some(c) if c == QUESTION || c == name[i] => {
                i += 1;
                j += 1;
            }
            _ => {
                let Some((after, matched)) = star else {
                    return false;
                };
                j = after;
                i = matched + 1;
                star = Some((j, i));
            }
        }
    }
    pattern[j..].iter().all(|&ch| ch == STAR)
}

fn check_cancel(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            windows_error(ERROR_CANCELLED, "Search canceled"),
        ));
    }
    Ok(())
}

fn fold_case<'a>(value: &[u16], buffer: &'a mut Vec<u16>) -> io::Result<&'a [u16]> {
    let length = i32::try_from(value.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            windows_error(ERROR_FILENAME_EXCED_RANGE, "Search text is too long"),
        )
    })?;
    if buffer.len() < value.len() {
        buffer.resize(value.len(), 0);
    }

    // ICU's default case fold is ordinary A-Z folding for ASCII. Most
    // disk names stay in the caller's reusable UTF-16 buffer on this path.
    if value.iter().all(|&unit| unit < 128) {
        for (dest, &unit) in buffer.iter_mut().zip(value) {
            *dest = u16::from((unit as u8).to_ascii_lowercase());
        }
        return Ok(&buffer[..value.len()]);
    }

    loop {
        let mut status = UErrorCode(0);
        // ICU reads and writes separate UTF-16 slices with explicit lengths.
        let written = unsafe {
            u_strFoldCase(
                buffer.as_mut_ptr(),
                buffer.len().try_into().expect("ICU buffer length"),
                value.as_ptr(),
                length,
                U_FOLD_CASE_DEFAULT,
                &mut status,
            )
        };
        if status == U_BUFFER_OVERFLOW_ERROR {
            buffer.resize(written as usize, 0);
            continue;
        }
        if status.0 > 0 {
            return Err(io::Error::other(windows_error(
                ERROR_NO_UNICODE_TRANSLATION,
                "Windows ICU case folding failed",
            )));
        }
        return Ok(&buffer[..written as usize]);
    }
}

/// A member of an archive that is larger than this is read by Windows instead of in memory.
const MEMBER_LIMIT: u64 = 64 << 20;

/// The text of a file, through the filter Windows has for its type.
fn read_contents(row: &Row<'_>, cancel: &AtomicBool) -> Option<Vec<u16>> {
    // Reading would download a file that is only in the cloud.
    if cancel.load(Ordering::Relaxed) || crate::shell::content::placeholder(row.attributes) {
        return None;
    }
    filter::text(&row.path(), cancel)
}

fn breaker() -> io::Result<words::Breaker> {
    words::Breaker::new().ok_or_else(|| {
        io::Error::other(windows_error(
            ERROR_NOT_SUPPORTED,
            "Windows has no word breaker",
        ))
    })
}
/// A time broken into the local calendar date Explorer's menu talks about, with the day counted
/// from 1970 so that a week or a month can be measured.
pub(crate) struct Date {
    pub year: i32,
    pub month: u32,
    pub days: i64,
}

pub(crate) fn local_date(time: SystemTime) -> Option<Date> {
    let local = crate::details::local_time(time)?;
    Some(Date {
        year: i32::from(local.wYear),
        month: u32::from(local.wMonth),
        days: days_from_civil(
            i32::from(local.wYear),
            u32::from(local.wMonth),
            u32::from(local.wDay),
        ),
    })
}

/// The day a date falls on, counted from 1970-01-01: Howard Hinnant's days-from-civil, which
/// Explorer's week and month spans are measured with.
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = i64::from(if month <= 2 { year - 1 } else { year });
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year =
        (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The day of the week a day count falls on, counting Sunday as the first day of Explorer's week.
pub(crate) fn weekday(days: i64) -> i64 {
    // 1970-01-01 was a Thursday.
    (days + 4).rem_euclid(7)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names a search finds, and whether each is inside an archive.
    fn found(root: &Path, query: &str, filters: Filters) -> Vec<(String, bool)> {
        let stop = AtomicBool::new(false);
        let (_, source) =
            listing::read_folder(root, SortSpec::default(), &stop, false, None).unwrap();
        let live = Live::default();
        let results = find(
            (root, &source),
            query,
            &Order::default(),
            false,
            &stop,
            Some(&live),
            filters,
        )
        .unwrap();
        assert_eq!(live.take().len(), results.entries.len());
        let mut names: Vec<_> = results
            .entries
            .iter()
            .map(|entry| {
                // What is inside an archive must always say so. Commands on files rely on it.
                let inside = entry.path.ancestors().skip(1).any(Path::is_file);
                assert_eq!(entry.archive().is_some(), inside);
                (entry.name().to_owned(), inside)
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn archives_are_searched_as_explorer_searches_them() {
        use listing::zip::tests::{Scratch, item, pack};
        let _apartment = crate::shell::Apartment::ole().unwrap();
        let scratch = Scratch::new("search-archives");
        let folder = &scratch.0;
        fs::create_dir(folder.join("below")).unwrap();
        fs::write(folder.join("zebra plain.txt"), "needle").unwrap();
        let mut deflated = item("zebra notes/story.txt", "a needle in a haystack");
        deflated.deflate = true;
        pack(
            &folder.join("below").join("pack.zip"),
            b"",
            &[
                item("inner/zebra one.txt", "nothing"),
                item("inner/zebra two.png", "needle"),
                deflated,
            ],
        );
        // Explorer does not look into an archive that is itself in an archive.
        let nested = folder.join("nested.zip");
        pack(&nested, b"", &[item("zebra nested.txt", "x")]);
        let bytes = fs::read(&nested).unwrap();
        fs::remove_file(&nested).unwrap();
        let mut inner = item("nested.zip", "");
        inner.text = &bytes;
        pack(&folder.join("outer.zip"), b"", &[inner]);
        // Not an archive at all, whatever it is called.
        fs::write(folder.join("broken.zip"), "zebra").unwrap();

        let off = Filters::default();
        let on = Filters {
            archives: true,
            ..off
        };
        let plain = ("zebra plain.txt".to_owned(), false);
        let inside = |name: &str| (name.to_owned(), true);
        assert_eq!(found(folder, "zebra", off), std::slice::from_ref(&plain));
        assert_eq!(
            found(folder, "zebra", on),
            [
                inside("zebra notes"),
                inside("zebra one.txt"),
                plain.clone(),
                inside("zebra two.png"),
            ]
        );
        // With the current folder alone, an archive counts as one of its subfolders.
        let shallow = Filters {
            subfolders: false,
            ..on
        };
        assert_eq!(
            found(folder, "zebra", shallow),
            std::slice::from_ref(&plain)
        );
        let pictures = Filters {
            kind: Some(Kind::Picture),
            ..on
        };
        assert_eq!(found(folder, "zebra", pictures), [inside("zebra two.png")]);
        assert_eq!(
            found(folder, "zebra ext:png", on),
            [inside("zebra two.png")]
        );
        let contents = Filters {
            contents: true,
            ..on
        };
        // Windows reads the text in a ZIP as that of the file itself. It has no text for a
        // picture, whatever is in it.
        let mut whole = vec![("pack.zip".to_owned(), false)];
        if crate::shell::on_windows_server() {
            println!("Skipped: the text of a whole ZIP. Windows Server has no text filter for it.");
            whole.clear();
        }
        assert_eq!(
            found(folder, "needle", contents),
            [&whole[..], &[inside("story.txt"), plain.clone()]].concat()
        );
        assert_eq!(
            found(
                folder,
                "needle",
                Filters {
                    archives: false,
                    ..contents
                }
            ),
            [&whole[..], &[plain]].concat()
        );
        // The same text is found from inside, in the folder that is open and below it.
        let pack = folder.join("below").join("pack.zip");
        assert_eq!(found(&pack, "needle", contents), [inside("story.txt")]);
        assert_eq!(found(&pack.join("inner"), "needle", contents), []);

        let stop = AtomicBool::new(true);
        let cancelled = find(
            (folder, &listing::Source::Disk),
            "zebra",
            &Order::default(),
            false,
            &stop,
            None,
            on,
        );
        assert!(cancelled.is_err());
    }

    #[test]
    fn a_search_has_no_limit() {
        use listing::zip::tests::{Scratch, item, pack};
        let scratch = Scratch::new("search-limit");
        let names: Vec<_> = (0..12_345).map(|n| format!("many {n}.txt")).collect();
        let items: Vec<_> = names.iter().map(|name| item(name, "")).collect();
        pack(&scratch.0.join("many.zip"), b"", &items);
        let on = Filters {
            archives: true,
            ..Default::default()
        };
        // The archive itself is one more.
        assert_eq!(found(&scratch.0, "many", on).len(), names.len() + 1);
    }

    /// Explicit read-only drive measurement. No paths or matches are printed.
    #[test]
    #[ignore = "requires RSEXPLORER_BENCH_DRIVE and walks local directory metadata"]
    fn measure_drive() {
        let root = std::path::PathBuf::from(std::env::var_os("RSEXPLORER_BENCH_DRIVE").unwrap());
        assert!(
            root.is_absolute()
                && root.parent().is_none()
                && crate::shell::content::fixed_drive(&root)
        );
        let cancel = AtomicBool::new(false);
        let term = "wfprobe9bd34fe903";
        for round in 1..=2 {
            let start = std::time::Instant::now();
            let result = find(
                (&root, &listing::Source::Disk),
                term,
                &Order::default(),
                true,
                &cancel,
                None,
                Filters::default(),
            )
            .unwrap();
            eprintln!(
                "scan {round} time_ms={} hits={}",
                start.elapsed().as_millis(),
                result.entries.len()
            );
        }
    }

    #[test]
    #[ignore = "set RSEXPLORER_MEASURE_FOLDER to a disposable benchmark directory"]
    fn measure_search() {
        let Some(folder) = std::env::var_os("RSEXPLORER_MEASURE_FOLDER") else {
            return;
        };
        let filters = Filters {
            archives: std::env::var_os("RSEXPLORER_MEASURE_ARCHIVES").is_some(),
            ..Default::default()
        };
        let cancel = AtomicBool::new(false);
        // As in the app, the window's thread keeps COM running and each search has its own.
        let _window = crate::shell::Apartment::ole().unwrap();
        for query in ["nonexistent", "99999", "quarterly", "a", "*.txt"] {
            for n in 0..4 {
                let (elapsed, hits) = std::thread::scope(|scope| {
                    let search = || {
                        let live = Live::default();
                        let start = std::time::Instant::now();
                        let result = find(
                            (Path::new(&folder), &listing::Source::Disk),
                            query,
                            &Order::default(),
                            false,
                            &cancel,
                            Some(&live),
                            filters,
                        )
                        .unwrap();
                        let elapsed = start.elapsed();
                        let hits = result.entries.len();
                        assert_eq!(hits, live.take().len());
                        (elapsed, hits)
                    };
                    scope.spawn(search).join().unwrap()
                });
                eprintln!("search {query} {n} {hits} hits in {elapsed:.2?}");
            }
        }
    }
}
