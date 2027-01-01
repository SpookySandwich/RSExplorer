//! Searches with an index, without one and with a broken one, over the same made-up folders. All must find the same.
use super::*;
use crate::listing::{self, Entry, zip::tests::Scratch};
use crate::search::{DateSpan, Live, Order, Reach, Results, Search, SizeBand, local_date};
use rsexplorer_index::{Hit, rehearsal};
use std::{
    fs, io,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

/// No index at all, as on a network drive or without the service. It counts how often it is asked.
#[derive(Default)]
struct Absent(AtomicUsize);

impl Source for Absent {
    fn search(
        &self,
        _: &Path,
        _: bool,
        _: &Test,
        _: &AtomicBool,
        each: &mut dyn FnMut(Hit),
    ) -> Answer {
        self.0.fetch_add(1, Ordering::Relaxed);
        // What it says before it gives up must not count.
        each(hit("nowhere"));
        Answer::Elsewhere("a test".into())
    }
}

/// An index that knows of these paths alone, and is sure of it.
struct Knows(&'static [&'static str]);

impl Source for Knows {
    fn search(
        &self,
        _: &Path,
        _: bool,
        _: &Test,
        _: &AtomicBool,
        each: &mut dyn FnMut(Hit),
    ) -> Answer {
        self.0.iter().for_each(|path| each(hit(path)));
        Answer::Complete
    }
}

/// The real index over a real folder, and how many of its answers were whole.
struct Counting(Index, AtomicUsize);

impl Source for Counting {
    fn search(
        &self,
        folder: &Path,
        deep: bool,
        test: &Test,
        cancel: &AtomicBool,
        each: &mut dyn FnMut(Hit),
    ) -> Answer {
        let answer = self.0.search(folder, deep, test, cancel, each);
        self.1
            .fetch_add(usize::from(answer == Answer::Complete), Ordering::Relaxed);
        answer
    }
}

fn hit(path: &str) -> Hit {
    Hit {
        path: path.into(),
        dir: false,
    }
}

static GO_ON: AtomicBool = AtomicBool::new(false);

fn search<'a>(names: &'a Names, query: &'a str, filters: Filters) -> Search<'a> {
    Search {
        names: Some(names),
        query,
        visibility: listing::Visibility::new(false),
        cancel: &GO_ON,
        filters,
    }
}

/// The paths below `root` that the entries have, sorted.
fn below(root: &Path, entries: &[Entry]) -> Vec<String> {
    let mut paths: Vec<_> = entries
        .iter()
        .map(|entry| {
            let path = entry.path.strip_prefix(root).unwrap_or(&entry.path);
            path.to_str().unwrap().to_owned()
        })
        .collect();
    paths.sort();
    paths
}

/// What a search finds below `root`. It must have shown each of them once, and nothing else.
fn found(names: &Names, root: &Path, query: &str, filters: Filters) -> Vec<String> {
    let live = Live::default();
    let results = search(names, query, filters)
        .run(
            (root, &listing::Source::Disk),
            &Order::default(),
            Some(&live),
        )
        .unwrap();
    let paths = below(root, &results.entries);
    assert_eq!(below(root, &live.take()), paths, "{query}: shown as found");
    paths
}

/// Folders and files of every sort that the rules of a search treat in their own way.
fn made_up(name: &str) -> Scratch {
    let scratch = Scratch::new(name);
    let root = &scratch.0;
    for folder in [
        r"Reports 2025\old",
        r"Reports 2025\hidden\deep",
        r"photos\été",
        "empty",
        r"x\y\z",
    ] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    for (file, text) in [
        ("report.docx", "needle"),
        ("airport.txt", "plain"),
        (
            r"Reports 2025\quarterly_report_v2.txt",
            "a needle in a haystack",
        ),
        (r"Reports 2025\old\Café menu.txt", ""),
        (r"Reports 2025\old\2026报告.txt", "x"),
        (r"Reports 2025\hidden\deep\report hidden.txt", "x"),
        (r"photos\IMG_0042.JPG", "12345"),
        (r"photos\été\ＷＩＤＥ photo.png", "1234567890"),
        (r"photos\été\smile 🙂 report.txt", "x"),
        (r"x\y\z\レポート.pdf", "x"),
        (r"x\y\z\no extension", "x"),
        (r"x\y\.dotfile", "x"),
        (r"x\y\Straße.TXT", "x"),
        (r"x\ﬁle ligature.txt", "x"),
        (r"x\$100 report-final (copy).txt", "x"),
    ] {
        fs::write(root.join(file), text).unwrap();
    }
    fs::write(root.join(r"x\large report.bin"), vec![0; 20 << 10]).unwrap();
    // A hidden folder is not looked into, whatever the index has in it.
    let attrib = std::process::Command::new("attrib")
        .arg("+h")
        .arg(root.join(r"Reports 2025\hidden"))
        .status();
    assert!(attrib.unwrap().success());
    scratch
}

/// The one thing that matters most: with the index a search finds just what it finds without.
#[test]
fn the_index_only_saves_reading() {
    let _apartment = crate::shell::Apartment::ole().unwrap();
    let scratch = made_up("search-names");
    let root = scratch.0.as_path();
    // A link can lead back up. It is listed and not followed.
    let link = root.join("link report");
    let made = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/j"])
        .args([&link, &root.join("photos")])
        .output();
    assert!(made.unwrap().status.success());
    let pipe = format!("rsexplorer-search-names-{}", std::process::id());
    let _service = rehearsal::start(root, &pipe).unwrap();
    let index = Counting(Index::at(&pipe), AtomicUsize::new(0));
    let absent = Absent::default();

    let mut hits = 0;
    let mut same = |query: &str, filters: Filters| {
        let read = found(&absent, root, query, filters);
        assert_eq!(
            found(&index, root, query, filters),
            read,
            "{query} {filters:?}"
        );
        hits += read.len();
    };
    let default = Filters::default();
    let queries = [
        "report",
        "port",
        "REPORT final",
        "100",
        "cafe",
        "café",
        "报告",
        "告",
        "wide",
        "strasse",
        "smile",
        "レポ",
        "nothing like it",
        "*.txt",
        "*.*",
        "*re*rt*",
        "img_????.jpg",
        "?eport.docx",
        "*",
        "report OR photo",
        "report NOT final",
        "NOT report",
        "ext:txt",
        "ext:.TXT report",
        "name:~<rep",
        "name:=\"report.docx\"",
        "kind:picture",
        "kind:folder",
        "kind:document report",
        "kind:<>folder",
        "size:>10KB",
        "size:0",
        "size:<10 ext:txt",
        "System.DateModified:>=2020-01-01 report",
        "System.DateModified:<2001-01-01",
        "a/b",
        "&",
        "System.ItemFolderNameDisplay:old",
        "content:needle",
        "System.FileExtension:<>.txt",
    ];
    for query in queries {
        same(query, default);
    }
    for query in ["report", "*.txt", "photo", "kind:folder", "NOT report"] {
        for filters in [
            Filters {
                subfolders: false,
                ..default
            },
            Filters {
                kind: Some(Kind::Picture),
                ..default
            },
            Filters {
                kind: Some(Kind::Folder),
                ..default
            },
            Filters {
                kind: Some(Kind::Other),
                ..default
            },
            Filters {
                size: Some(SizeBand::Empty),
                ..default
            },
            Filters {
                size: Some(SizeBand::Small),
                ..default
            },
            Filters {
                date: Some(DateSpan::Today),
                ..default
            },
            Filters {
                date: Some(DateSpan::ThisWeek),
                ..default
            },
            Filters {
                date: Some(DateSpan::LastYear),
                ..default
            },
            Filters {
                archives: true,
                ..default
            },
            Filters {
                contents: true,
                ..default
            },
        ] {
            same(query, filters);
        }
    }
    same(
        "needle",
        Filters {
            contents: true,
            ..default
        },
    );
    assert!(hits > 200, "{hits} found in all");
    // It did answer, for all but the few that no index of names can help with.
    let answered = index.1.load(Ordering::Relaxed);
    assert!(answered > 50, "{answered} answers");
    // A folder below, one with another spelling, and one that only a link leads to.
    for folder in ["Reports 2025", "REPORTS 2025", r"link report\été"] {
        let folder = root.join(folder);
        let read = found(&absent, &folder, "*.txt", default);
        assert!(!read.is_empty());
        assert_eq!(found(&index, &folder, "*.txt", default), read);
    }
    assert!(index.1.load(Ordering::Relaxed) >= answered + 3);

    // What was made, renamed or deleted a moment ago is known to the next search.
    fs::write(root.join(r"x\y\z\new one.tmp"), "").unwrap();
    assert_eq!(
        found(&index, root, "*.tmp", default),
        [r"x\y\z\new one.tmp"]
    );
    fs::rename(root.join(r"x\y\z"), root.join(r"x\y\moved")).unwrap();
    assert_eq!(
        found(&index, root, "*.tmp", default),
        [r"x\y\moved\new one.tmp"]
    );
    fs::remove_file(root.join(r"x\y\moved\new one.tmp")).unwrap();
    assert_eq!(found(&index, root, "*.tmp", default), Vec::<String>::new());
    fs::remove_dir(link).unwrap();
}

/// A folder in which the index has nothing is not opened. The rules of a search apply to all that is.
#[test]
fn the_index_is_believed_and_what_it_names_is_looked_at() {
    let _apartment = crate::shell::Apartment::ole().unwrap();
    let scratch = made_up("search-believed");
    let root = scratch.0.as_path();
    let find = |names: &Names| found(names, root, "report", Filters::default());
    let right_here = ["Reports 2025", "report.docx"];
    assert_eq!(
        find(&Knows(&[])),
        right_here,
        "only the folder itself is read"
    );
    let all_of_it = Knows(&[
        r"Reports 2025\quarterly_report_v2.txt",
        // Gone, in a hidden folder, no folder at all, and no match.
        r"Reports 2025\report gone.txt",
        r"Reports 2025\hidden\deep\report hidden.txt",
        r"airport.txt\report.txt",
        r"photos\IMG_0042.JPG",
    ]);
    let named = [
        "Reports 2025",
        r"Reports 2025\quarterly_report_v2.txt",
        "report.docx",
    ];
    assert_eq!(find(&all_of_it), named);
    // A path that leads out of the folder makes all of the answer worthless.
    let everything = find(&Absent::default());
    assert!(everything.len() > named.len());
    assert_eq!(find(&Knows(&[r"..\report.txt"])), everything);
    assert_eq!(find(&Knows(&[r"C:\Windows\report.txt"])), everything);
}

#[test]
fn an_index_is_asked_only_what_it_can_help_with() {
    let _apartment = crate::shell::Apartment::ole().unwrap();
    let scratch = made_up("search-asked");
    let absent = Absent::default();
    let asked = |query: &str, filters: Filters| {
        let before = absent.0.load(Ordering::Relaxed);
        found(&absent, &scratch.0, query, filters);
        absent.0.load(Ordering::Relaxed) - before
    };
    let default = Filters::default();
    assert_eq!(asked("report", default), 1);
    assert_eq!(
        asked(
            "report",
            Filters {
                subfolders: false,
                ..default
            }
        ),
        0
    );
    // Any file may hold the word, and any may have been made by someone else.
    assert_eq!(
        asked(
            "report",
            Filters {
                contents: true,
                ..default
            }
        ),
        0
    );
    assert_eq!(asked("NOT report", default), 0);
    // Of the files that may hold it, only the pictures are read.
    let pictures = Filters {
        contents: true,
        kind: Some(Kind::Picture),
        ..default
    };
    assert_eq!(asked("report", pictures), 1);
}

fn wants(query: &str, filters: Filters) -> Test {
    let _apartment = crate::shell::Apartment::ole().unwrap();
    let breaker = crate::search::breaker().unwrap();
    let rule = Rule::compile(query, &breaker, &GO_ON).unwrap();
    wanted(&rule, filters, SystemTime::now())
}

#[test]
fn a_search_is_told_to_the_index_as_far_as_it_goes() {
    let word = |word: &str| Test::Word(word.into());
    let default = Filters::default();
    assert_eq!(
        wants("Report 报", default),
        Test::All(vec![word("Report"), word("报")])
    );
    let text = Test::All(vec![Test::File, Test::Text(".txt".into())]);
    assert_eq!(wants("*.txt", default), text);
    // Windows also takes the letters around the star for two words.
    let like = Test::Like("re*rt*".into());
    let words = Test::All(vec![word("re"), word("rt")]);
    assert_eq!(wants("re*rt", default), Test::Any(vec![like, words]));
    assert_eq!(wants("*.*", default), Test::anything());
    assert_eq!(wants("a/b", default), Test::nothing());
    assert_eq!(wants("kind:folder", default), of_kinds(Kind::Folder.mask()));
    assert_eq!(wants("NOT report", default), Test::anything());
    let contents = Filters {
        contents: true,
        ..default
    };
    assert_eq!(wants("report", contents), Test::anything());
    assert_eq!(
        wants("report ext:txt", contents),
        wants("ext:txt", default),
        "only the text files are read for the word"
    );
    assert_eq!(wants("content:needle", default), Test::File);
    let small = Filters {
        size: Some(SizeBand::Small),
        ..default
    };
    let bytes = Test::Size((16 << 10) + 1, 1 << 20);
    assert_eq!(
        wants("report", small),
        Test::All(vec![word("report"), bytes])
    );
    let archives = Filters {
        archives: true,
        ..default
    };
    let Test::Any(either) = wants("report", archives) else {
        panic!("an archive is worth a look whatever it is called");
    };
    assert!(matches!(&either[1], Test::Extension(types) if types.iter().any(|one| one == "zip")));
}

#[test]
fn a_band_of_sizes_and_its_bytes_agree() {
    let mut next = 0;
    for band in SizeBand::ALL {
        let (least, most) = band.bytes();
        assert_eq!(least, next, "{band:?}");
        assert_eq!(
            (SizeBand::for_bytes(least), SizeBand::for_bytes(most)),
            (band, band)
        );
        next = most.wrapping_add(1);
    }
    assert_eq!(next, 0, "the last one has no end");
}

#[test]
fn a_span_of_days_is_what_the_index_is_asked_for() {
    let now = SystemTime::now();
    let today = local_date(now).unwrap().days;
    for span in [
        DateSpan::Today,
        DateSpan::Yesterday,
        DateSpan::ThisWeek,
        DateSpan::LastWeek,
        DateSpan::ThisMonth,
        DateSpan::LastMonth,
        DateSpan::ThisYear,
        DateSpan::LastYear,
    ] {
        let filters = Filters {
            date: Some(span),
            ..Filters::default()
        };
        let Test::Modified(first, last) = wants("*.*", filters) else {
            panic!("{span:?}");
        };
        // Every moment of the last two years that the span holds is in what is asked for.
        for hours in 0..=24 * 760 {
            let ago = std::time::Duration::from_secs(hours * 3600);
            let time = now - ago;
            let since = time.duration_since(SystemTime::UNIX_EPOCH).unwrap();
            let ticks = i64::try_from(since.as_nanos() / 100).unwrap() + 116_444_736_000_000_000;
            assert!(
                !span.holds(time, now) || (first..=last).contains(&ticks),
                "{span:?} {hours}"
            );
        }
        let (from, to) = span.days(&local_date(now).unwrap());
        assert!(from <= to && to <= today + 366);
    }
}

/// A search in a folder that Windows has indexed, where that index answers `rows` and ends as `end` says.
fn in_indexed(query: &str, filters: Filters, rows: &[&str], end: Result<(), &str>) -> Vec<String> {
    let _apartment = crate::shell::Apartment::ole().unwrap();
    // The tests run side by side.
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let call = CALLS.fetch_add(1, Ordering::Relaxed);
    let scratch = made_up(&format!("search-windows-{call}"));
    let root = scratch.0.as_path();
    let absent = Absent::default();
    let search = search(&absent, query, filters);
    let live = Live::default();
    let look = |reach: Reach, live: Option<&Live>| {
        search.walk((root, &listing::Source::Disk), reach, live)
    };
    let windows = |each: &mut dyn FnMut(Entry)| -> io::Result<()> {
        for row in rows {
            let path: PathBuf = root.join(row);
            each(listing::Record::file(path, false, Some(1), None, false));
        }
        end.map_err(io::Error::other)
    };
    let results: Results = search.with_windows(&look, windows, Some(&live)).unwrap();
    let paths = below(root, &results.entries);
    assert_eq!(below(root, &live.take()), paths, "each is shown once");
    paths
}

/// By name, without what is only in a file.
const NAMED: [&str; 2] = [r"Reports 2025\quarterly_report_v2.txt", "report.docx"];

#[test]
fn an_empty_windows_index_leaves_what_is_found_by_name() {
    let found = in_indexed("report ext:docx", Filters::default(), &[], Ok(()));
    assert_eq!(found, [NAMED[1]]);
    // Nothing says that a file holds the word, and that is no error.
    let nothing = in_indexed("content:needle", Filters::default(), &[], Ok(()));
    assert_eq!(nothing, Vec::<String>::new());
}

#[test]
fn a_partial_windows_index_adds_what_it_has_and_hides_nothing() {
    // It knows one of the names, in another case, and a file by its text.
    let rows = ["REPORT.docx", r"photos\minutes.txt", r"photos\minutes.txt"];
    let found = in_indexed(
        "quarterly OR name:report.docx",
        Filters::default(),
        &rows,
        Ok(()),
    );
    assert_eq!(found, [NAMED[0], r"photos\minutes.txt", NAMED[1]]);
}

#[test]
fn a_windows_index_that_is_off_or_breaks_off_is_no_error() {
    let query = "quarterly OR name:report.docx";
    assert_eq!(
        in_indexed(query, Filters::default(), &[], Err("off")),
        NAMED
    );
    let broken = in_indexed(
        query,
        Filters::default(),
        &[r"photos\minutes.txt"],
        Err("broke off"),
    );
    assert_eq!(broken, [NAMED[0], r"photos\minutes.txt", NAMED[1]]);
    // What it would have known is then read from the files.
    let needle = in_indexed("content:needle", Filters::default(), &[], Err("off"));
    assert_eq!(needle, [NAMED[0]]);
    let contents = Filters {
        contents: true,
        ..Filters::default()
    };
    assert_eq!(in_indexed("needle", contents, &[], Err("off")), [NAMED[0]]);
    assert_eq!(
        in_indexed("needle", contents, &[], Ok(())),
        Vec::<String>::new()
    );
}

/// What only a file can tell is left to Windows' index, and never guessed at in a "not".
#[test]
fn names_answer_for_themselves_alone_in_a_mixed_search() {
    let find = |query: &str| in_indexed(query, Filters::default(), &[], Ok(()));
    assert_eq!(find("quarterly OR content:needle"), [NAMED[0]]);
    assert_eq!(find("quarterly content:needle"), Vec::<String>::new());
    assert_eq!(find("quarterly NOT content:needle"), Vec::<String>::new());
    assert_eq!(find("quarterly NOT docx"), [NAMED[0]]);
}
