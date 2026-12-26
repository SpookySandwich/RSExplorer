//! Apply the Windows condition tree to a directory walk. A search on a
//! removable drive or in an unindexed folder should still understand the
//! same property names, units, dates and Boolean operators.
use super::{
    Entry, Filters, Kinds, Row, fold_case, names, read_contents, wildcard,
    words::{self, Breaker, Term},
};
use crate::{
    listing::{SortColumn, groups::Property},
    shell::{
        facts,
        query::{self, Condition, Value},
    },
};
use rsexplorer_index::Test;
use std::{
    cell::OnceCell, cmp::Ordering, io, path::Path, sync::atomic::AtomicBool, time::SystemTime,
};
use windows::Win32::{
    Foundation::PROPERTYKEY,
    System::{Com::StructuredStorage::PROPVARIANT, Search::Common::*},
};

/// Whether a search is nothing but words, which need no parser. A word in capitals can be an
/// operator in the display language.
fn plain(text: &str) -> bool {
    text.split_ascii_whitespace().all(|word| {
        word.bytes().all(|b| b.is_ascii_alphanumeric())
            && word
                .bytes()
                .any(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

/// Windows has these two words for every file it searches the contents of, so Explorer finds
/// everything for them.
const EVERYWHERE: [&str; 2] = ["desktop", "1"];

/// One thing a search asks of a text.
pub(super) struct Need {
    operation: CONDITION_OPERATION,
    /// The text asked for, folded for the operations that compare whole values.
    pattern: Vec<u16>,
    term: Term,
}

impl Need {
    fn new(operation: CONDITION_OPERATION, text: &str, breaker: &Breaker) -> io::Result<Self> {
        Ok(Self {
            operation,
            pattern: fold(text)?,
            term: Term::new(text, breaker),
        })
    }

    fn is_met_by(&self, text: &[u16], breaker: &Breaker) -> bool {
        match self.operation {
            COP_IMPLICIT | COP_WORD_STARTSWITH => self.term.is_in(text, false, breaker),
            COP_WORD_EQUAL => self.term.is_in(text, true, breaker),
            operation => {
                let mut folded = Vec::new();
                fold_case(text, &mut folded)
                    .is_ok_and(|text| text_matches(text, operation, &self.pattern))
            }
        }
    }

    /// What the index is asked for: every name that meets this, or that ends in something that does.
    /// That is enough for an extension too.
    fn wanted(&self, end: bool) -> Test {
        let Ok(pattern) = String::from_utf16(&self.pattern) else {
            return Test::anything();
        };
        match self.operation {
            COP_IMPLICIT | COP_WORD_STARTSWITH | COP_WORD_EQUAL => self.term.wanted(),
            _ if pattern.is_empty() => Test::anything(),
            COP_DOSWILDCARDS if end => Test::Like(format!("*{pattern}")),
            COP_DOSWILDCARDS => Test::like(&pattern),
            COP_VALUE_STARTSWITH | COP_VALUE_ENDSWITH | COP_VALUE_CONTAINS | COP_EQUAL => {
                Test::Text(pattern)
            }
            _ => Test::anything(),
        }
    }

    fn is_met_by_str(&self, text: &str, breaker: &Breaker) -> bool {
        self.is_met_by(&text.encode_utf16().collect::<Vec<_>>(), breaker)
    }
}

pub(super) enum Rule<'a> {
    All(Vec<Self>),
    Any(Vec<Self>),
    Not(Box<Self>),
    Kind(Kinds, bool),
    Size(CONDITION_OPERATION, u64),
    Date(SortColumn, CONDITION_OPERATION, SystemTime),
    Text(String, Need),
    Property(Property<'a>, Need),
    /// Any other property, which Windows reads from the file and compares by its type.
    Value(PROPERTYKEY, CONDITION_OPERATION, PROPVARIANT),
    Never,
}

fn fold(text: &str) -> io::Result<Vec<u16>> {
    let mut buf = Vec::new();
    let input = text.encode_utf16().collect::<Vec<_>>();
    let len = fold_case(&input, &mut buf)?.len();
    buf.truncate(len);
    Ok(buf)
}

fn compare<T: Ord>(value: T, op: CONDITION_OPERATION, target: T) -> bool {
    match op {
        COP_GREATERTHAN => value > target,
        COP_GREATERTHANOREQUAL => value >= target,
        COP_LESSTHAN => value < target,
        COP_LESSTHANOREQUAL => value <= target,
        COP_NOTEQUAL => value != target,
        _ => value == target,
    }
}

/// The least and the most that `op` takes for a value compared with `target`. `None` if that is not
/// one stretch of them.
fn stretch(op: CONDITION_OPERATION, target: u64) -> Option<(u64, u64)> {
    Some(match op {
        COP_GREATERTHAN => (target.saturating_add(1), u64::MAX),
        COP_GREATERTHANOREQUAL => (target, u64::MAX),
        COP_LESSTHAN => (0, target.saturating_sub(1)),
        COP_LESSTHANOREQUAL => (0, target),
        COP_NOTEQUAL => return None,
        _ => (target, target),
    })
}

/// A time in the ticks of 100 ns since 1601 that a drive keeps it in.
fn ticks(time: SystemTime) -> Option<u64> {
    const UNIX: u64 = 116_444_736_000_000_000;
    let since = time.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    u64::try_from(since.as_nanos() / 100)
        .ok()?
        .checked_add(UNIX)
}

/// Whether a condition on this property of an item is one that its folder answers, by the item's
/// name or its place. The rest are asked of the file.
fn is_in_folder(key: &str) -> bool {
    matches!(
        key,
        "" | "*"
            | "System.ItemNameDisplay"
            | "System.FileName"
            | "System.FileExtension"
            | "System.StructuredQuery.Virtual.Type"
            | "System.ItemTypeText"
            | "System.ItemType"
            | "System.ItemFolderNameDisplay"
            | "System.ItemFolderPathDisplay"
            | "System.ItemPathDisplay"
    )
}

/// The operations on a whole value. Those on words are in `words`.
fn text_matches(value: &[u16], op: CONDITION_OPERATION, pattern: &[u16]) -> bool {
    if pattern.is_empty() {
        return compare(value, op, pattern);
    }
    match op {
        COP_DOSWILDCARDS => wildcard(value, pattern),
        COP_VALUE_STARTSWITH => words::length_of(value, pattern).is_some(),
        COP_VALUE_ENDSWITH => words::ends_with(value, pattern),
        COP_VALUE_CONTAINS | COP_WORD_EQUAL | COP_WORD_STARTSWITH => {
            words::find(value, pattern).is_some()
        }
        COP_VALUE_NOTCONTAINS => words::find(value, pattern).is_none(),
        COP_EQUAL => words::equal(value, pattern),
        COP_NOTEQUAL => !words::equal(value, pattern),
        _ => compare(value, op, pattern),
    }
}

fn is_type(list: &[Condition]) -> bool {
    let word = |condition: &Condition, name: &str| matches!(condition, Condition::Leaf(key, COP_WORD_STARTSWITH | COP_WORD_EQUAL, _) if key == name);
    matches!(list, [a, b] if word(a, "System.ItemType") && word(b, "System.ItemTypeText"))
}

impl<'a> Rule<'a> {
    pub(super) fn compile(
        text: &str,
        breaker: &Breaker,
        cancel: &'a AtomicBool,
    ) -> io::Result<Self> {
        if !plain(text)
            && let Some(condition) = query::parse(text)
        {
            return Self::build(condition, breaker, cancel);
        }
        text.split_whitespace()
            .map(|word| {
                Ok(Self::Text(
                    "*".into(),
                    Need::new(COP_WORD_STARTSWITH, word, breaker)?,
                ))
            })
            .collect::<io::Result<_>>()
            .map(Self::All)
    }

    /// Whether only names matter to this rule, so that an index of names can answer it.
    pub(super) fn is_words(&self) -> bool {
        match self {
            Self::All(parts) => !parts.is_empty() && parts.iter().all(Self::is_words),
            Self::Text(key, need) => key == "*" && need.operation == COP_WORD_STARTSWITH,
            _ => false,
        }
    }

    /// For a rule of words alone.
    pub(super) fn matches_name(&self, name: &[u16], breaker: &Breaker) -> bool {
        match self {
            Self::All(parts) => parts.iter().all(|part| part.matches_name(name, breaker)),
            Self::Text(_, need) => need.is_met_by(name, breaker),
            _ => false,
        }
    }

    /// What the index is asked for: all that this can match, and as little else as the index can tell
    /// apart. With `contents`, words can be anywhere in a file.
    pub(super) fn wanted(&self, contents: bool) -> Test {
        let each = |parts: &[Self]| parts.iter().map(|part| part.wanted(contents)).collect();
        match self {
            Self::All(parts) => Test::all(each(parts)),
            Self::Any(parts) => Test::any(each(parts)),
            Self::Never => Test::nothing(),
            Self::Kind(kinds, false) => names::of_kinds(*kinds),
            Self::Size(op, size) => {
                stretch(*op, *size).map_or(Test::File, |(least, most)| Test::Size(least, most))
            }
            Self::Date(SortColumn::Modified, op, date) => ticks(*date)
                .and_then(|date| stretch(*op, date))
                .map_or_else(Test::anything, |(first, last)| {
                    let signed = |ticks| i64::try_from(ticks).unwrap_or(i64::MAX);
                    Test::Modified(signed(first), signed(last))
                }),
            Self::Text(key, need) => match key.as_str() {
                "" | "*" if contents => Test::anything(),
                "" | "*" | "System.ItemNameDisplay" | "System.FileName" => need.wanted(false),
                "System.FileExtension" | "System.ItemType" => match need.operation {
                    COP_NOTEQUAL | COP_VALUE_NOTCONTAINS => Test::anything(),
                    _ => Test::all(vec![Test::File, need.wanted(true)]),
                },
                "System.Search.Contents" => Test::File,
                _ => Test::anything(),
            },
            Self::Kind(..)
            | Self::Date(..)
            | Self::Not(_)
            | Self::Property(..)
            | Self::Value(..) => Test::anything(),
        }
    }

    /// Whether anything in this is asked of the files themselves.
    pub(super) fn asks_files(&self, contents: bool) -> bool {
        match self {
            Self::All(parts) | Self::Any(parts) => {
                parts.iter().any(|part| part.asks_files(contents))
            }
            Self::Not(part) => part.asks_files(contents),
            Self::Property(..) | Self::Value(..) => true,
            Self::Text(key, _) => match key.as_str() {
                "" | "*" => contents,
                key => !is_in_folder(key),
            },
            Self::Kind(..) | Self::Size(..) | Self::Date(..) | Self::Never => false,
        }
    }

    /// The part of this that folders answer by themselves. It matches only what the whole rule is sure
    /// to match, whatever the files say.
    pub(super) fn of_folders(self) -> Self {
        self.without_files(true)
    }

    fn without_files(self, sure: bool) -> Self {
        let each = |parts: Vec<Self>, sure| {
            parts
                .into_iter()
                .map(|part| part.without_files(sure))
                .collect()
        };
        match self {
            Self::All(parts) => Self::All(each(parts, sure)),
            Self::Any(parts) => Self::Any(each(parts, sure)),
            Self::Not(part) => Self::Not(Box::new(part.without_files(!sure))),
            // What a file might say counts against a match, and inside a "not" for it.
            part if part.asks_files(false) && sure => Self::Never,
            part if part.asks_files(false) => Self::All(Vec::new()),
            part => part,
        }
    }

    fn build(condition: Condition, breaker: &Breaker, cancel: &'a AtomicBool) -> io::Result<Self> {
        let build = |node| Self::build(node, breaker, cancel);
        Ok(match condition {
            Condition::All(list) => {
                Self::All(list.into_iter().map(build).collect::<io::Result<_>>()?)
            }
            // "type:" looks for words in the type and in its name, and finds nothing in Explorer.
            Condition::Any(list) if is_type(&list) => Self::Never,
            Condition::Any(list) => {
                Self::Any(list.into_iter().map(build).collect::<io::Result<_>>()?)
            }
            Condition::Not(child) => Self::Not(Box::new(build(*child)?)),
            Condition::Leaf(_, op, Value::Size(size)) => Self::Size(op, size),
            Condition::Leaf(key, op, Value::Other(value)) => match facts::key(&key) {
                Some(key) => Self::Value(key, op, value),
                None => Self::Never,
            },
            Condition::Leaf(key, op, Value::Date(date)) => Self::Date(
                match key.as_str() {
                    "System.DateCreated" => SortColumn::Created,
                    "System.DateAccessed" => SortColumn::Accessed,
                    _ => SortColumn::Modified,
                },
                op,
                date,
            ),
            Condition::Leaf(key, op, Value::Text(value)) if key == "System.Kind" => {
                let negative = matches!(op, COP_NOTEQUAL | COP_VALUE_NOTCONTAINS);
                let op = match op {
                    COP_NOTEQUAL => COP_EQUAL,
                    COP_VALUE_NOTCONTAINS => COP_VALUE_CONTAINS,
                    op => op,
                };
                let pattern = fold(&value)?;
                let kinds = Kinds::matching(|id| {
                    text_matches(&id.encode_utf16().collect::<Vec<_>>(), op, &pattern)
                });
                Self::Kind(kinds, negative)
            }
            Condition::Leaf(key, op, Value::Text(value)) => {
                let field = match key.as_str() {
                    "System.Author" => Some(SortColumn::Authors),
                    "System.Title" => Some(SortColumn::Title),
                    "System.Keywords" => Some(SortColumn::Tags),
                    "System.Image.Dimensions" => Some(SortColumn::Dimensions),
                    "System.FileAttributes" => Some(SortColumn::Attributes),
                    "System.Search.Contents" => None,
                    key if is_in_folder(key) => None,
                    _ => SortColumn::parse(&key),
                };
                let need = Need::new(op, &value, breaker)?;
                if let Some(field) = field {
                    Self::Property(Property::reader(field, cancel), need)
                } else {
                    Self::Text(key, need)
                }
            }
        })
    }

    fn evaluate(&self, c: &Candidate<'_>) -> bool {
        match self {
            Self::All(list) => list.iter().all(|t| t.evaluate(c)),
            Self::Any(list) => list.iter().any(|t| t.evaluate(c)),
            Self::Not(inner) => !inner.evaluate(c),
            Self::Kind(kinds, negative) => {
                kinds.intersects(Kinds::for_name(c.folded(), c.directory)) != *negative
            }
            Self::Size(op, value) => {
                !c.directory && c.size().is_some_and(|bytes| compare(bytes, *op, *value))
            }
            Self::Date(field, op, value) => c
                .time(*field)
                .is_some_and(|date| compare(date, *op, *value)),
            Self::Text(key, need) => c.text(key, need),
            Self::Value(key, op, value) => {
                facts::compare(&c.entry().path, key, value).map_or(*op == COP_NOTEQUAL, |found| {
                    found
                        .into_iter()
                        .any(|found| compare(found, *op, Ordering::Equal))
                })
            }
            Self::Never => false,
            Self::Property(reader, need) => reader
                .text(c.entry())
                .is_some_and(|text| need.is_met_by_str(&text, c.breaker)),
        }
    }

    pub(super) fn matches_member(
        &self,
        entry: &Entry,
        name: &[u16],
        filters: Filters,
        cancel: &AtomicBool,
        breaker: &Breaker,
        text: &dyn Fn() -> Option<Vec<u16>>,
    ) -> bool {
        self.evaluate(&Candidate {
            file: Object::Member(entry, text),
            directory: entry.is_dir,
            name,
            folded: OnceCell::new(),
            breaker,
            filters,
            cancel,
            entry: OnceCell::new(),
            contents: OnceCell::new(),
        })
    }

    pub(super) fn matched(
        &self,
        item: &Row<'_>,
        directory: bool,
        filters: Filters,
        cancel: &AtomicBool,
        breaker: &Breaker,
    ) -> Option<Entry> {
        let file = Object::Disk(item);
        let candidate = Candidate {
            file,
            directory,
            name: item.name,
            folded: OnceCell::new(),
            breaker,
            filters,
            cancel,
            entry: OnceCell::new(),
            contents: OnceCell::new(),
        };
        if !self.evaluate(&candidate) {
            return None;
        }
        Some(
            candidate
                .entry
                .into_inner()
                .unwrap_or_else(|| item.entry(false)),
        )
    }
}

#[derive(Clone, Copy)]
enum Object<'a> {
    Disk(&'a Row<'a>),
    Member(&'a Entry, &'a dyn Fn() -> Option<Vec<u16>>),
}

struct Candidate<'a> {
    file: Object<'a>,
    directory: bool,
    name: &'a [u16],
    folded: OnceCell<Vec<u16>>,
    breaker: &'a Breaker,
    filters: Filters,
    cancel: &'a AtomicBool,
    entry: OnceCell<Entry>,
    contents: OnceCell<Option<Vec<u16>>>,
}

impl Candidate<'_> {
    fn folded(&self) -> &[u16] {
        self.folded.get_or_init(|| {
            let mut buffer = Vec::new();
            let length = fold_case(self.name, &mut buffer).map_or(0, <[u16]>::len);
            buffer.truncate(length);
            buffer
        })
    }
    fn entry(&self) -> &Entry {
        match self.file {
            Object::Disk(item) => self.entry.get_or_init(|| item.entry(false)),
            Object::Member(entry, _) => entry,
        }
    }
    fn size(&self) -> Option<u64> {
        match self.file {
            Object::Disk(item) => Some(item.size),
            Object::Member(entry, _) => entry.size,
        }
    }
    fn time(&self, field: SortColumn) -> Option<std::time::SystemTime> {
        match self.file {
            Object::Disk(item) => crate::shell::folder::time_from_ticks(match field {
                SortColumn::Created => item.created,
                SortColumn::Accessed => item.accessed,
                _ => item.modified,
            }),
            Object::Member(entry, _) if field == SortColumn::Modified => entry.modified,
            _ => None,
        }
    }
    fn text(&self, key: &str, need: &Need) -> bool {
        let matches = |text: &str| need.is_met_by_str(text, self.breaker);
        let named = || need.is_met_by(self.name, self.breaker);
        let contents = || {
            !self.directory
                && self
                    .contents
                    .get_or_init(|| match self.file {
                        Object::Disk(item) => read_contents(item, self.cancel),
                        Object::Member(_, text) => text(),
                    })
                    .as_ref()
                    .is_some_and(|text| need.is_met_by(text, self.breaker))
        };
        let extension = || {
            let name = self.name;
            let start = name
                .iter()
                .rposition(|&unit| unit == u16::from(b'.'))
                .filter(|_| !self.directory);
            match start {
                Some(start) => need.is_met_by(&name[start..], self.breaker),
                None => matches!(need.operation, COP_NOTEQUAL | COP_VALUE_NOTCONTAINS),
            }
        };
        match key {
            "" | "*" => {
                named()
                    || self.filters.contents
                        && (EVERYWHERE.iter().any(|text| matches(text))
                            || facts::any(&self.entry().path, |text| {
                                need.is_met_by(text, self.breaker)
                            })
                            || contents())
            }
            "System.ItemNameDisplay" | "System.FileName" => named(),
            "System.FileExtension" | "System.ItemType" => extension(),
            "System.StructuredQuery.Virtual.Type" => extension() || matches(&self.entry().kind),
            "System.ItemTypeText" => matches(&self.entry().kind),
            "System.ItemFolderNameDisplay" => self
                .entry()
                .path
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|p| matches(&p.to_string_lossy())),
            "System.ItemFolderPathDisplay" => self
                .entry()
                .path
                .parent()
                .is_some_and(|p| matches(&p.to_string_lossy())),
            "System.ItemPathDisplay" => matches(&self.entry().path.to_string_lossy()),
            "System.Search.Contents" => contents(),
            key => facts::key(key).is_some_and(|key| {
                facts::texts(&self.entry().path, &key, |text| {
                    need.is_met_by(text, self.breaker)
                })
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn structured_queries_work_without_the_index_or_internet() {
        let root = std::env::temp_dir().join(format!(
            "RSExplorer AQS {}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let _guard = Scratch(root.clone());
        let child = root.join("Alpha folder");
        fs::create_dir(&child).unwrap();
        fs::write(root.join("Budget.xlsx"), vec![0u8; 1800]).unwrap();
        fs::write(root.join("data.csv"), "1234").unwrap();
        fs::write(root.join("Cover.png"), [0u8; 40]).unwrap();
        fs::write(child.join("notes.txt"), "This is the Needle.").unwrap();
        let bytes = std::iter::once(0xfeffu16)
            .chain("Needle in UTF16".encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        fs::write(root.join("Notes January.txt"), bytes).unwrap();
        let names = |text: &str| {
            let mut names = crate::search::find(
                (&root, &crate::listing::Source::Disk),
                text,
                &Default::default(),
                false,
                &false.into(),
                None,
                Filters::default(),
            )
            .unwrap()
            .entries
            .into_iter()
            .map(|entry| entry.name().to_owned())
            .collect::<Vec<_>>();
            names.sort();
            names
        };
        assert_eq!(names("a"), ["Alpha folder"]);
        assert_eq!(names("System.Kind:folder"), ["Alpha folder"]);
        assert_eq!(
            names("System.FileExtension:txt OR System.FileExtension:csv"),
            ["Notes January.txt", "data.csv", "notes.txt"]
        );
        assert_eq!(names("System.Size:>1KB"), ["Budget.xlsx"]);
        assert_eq!(
            names("System.ItemNameDisplay:*.txt NOT System.ItemNameDisplay:=\"notes.txt\""),
            ["Notes January.txt"]
        );
        assert_eq!(
            names("System.Search.Contents:needle"),
            ["Notes January.txt", "notes.txt"]
        );
        assert_eq!(names("System.ItemFolderNameDisplay:alpha"), ["notes.txt"]);
        assert_eq!(
            names("System.Kind:picture AND System.Size:>30"),
            ["Cover.png"]
        );
        assert_eq!(names("System.Size:0"), Vec::<String>::new());
        assert_eq!(names("System.DateModified:>=2020-01-01").len(), 6);
    }

    #[test]
    #[ignore = "Checks statement binding against the local Windows Search provider"]
    fn indexed_query_stays_scoped_and_reads_the_expected_property_order() {
        use crate::page::index;
        let never =
            std::env::temp_dir().join(format!("RSExplorer absent folder {}", std::process::id()));
        let query = index::Query {
            roots: std::slice::from_ref(&never),
            advanced: Some("System.FileExtension:txt OR System.Kind:picture"),
            ..Default::default()
        };
        let mut count = 0;
        index::query(query, &false.into(), |_| {
            count += 1;
            false
        })
        .unwrap();
        assert_eq!(count, 0);
    }
}
