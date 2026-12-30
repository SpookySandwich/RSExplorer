//! Tests of the tree module.

use super::search::Found;
use super::{Builder, FIRST_USER_RECORD, NONE, Named, Paths, ROOT, Rec, RecordState, SEGMENT, Search, Tree, make_ref};
use crate::query::tests::random;
use crate::query::{Item, Matcher};
use crate::usn::Change;
use crate::wanted::Test;
use crate::wtf8::Wtf8Buf;
use crate::{fold, num, wtf8};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

mod measure;
#[cfg(feature = "rehearsal")]
mod real;

/// A moment on the 500th day after 1970.
pub(crate) const DAY_500: i64 = (134_774 + 500) * 864_000_000_000 + 5;

/// Gives `look` a file of 1000 bytes with this name, changed at [`DAY_500`], as a search sees it.
pub(crate) fn item_named<T>(name: &str, look: impl FnOnce(Item<'_>) -> T) -> T {
    let mut tree = Tree::default();
    let state = RecordState {
        names: vec![(root_ref(), name.into())],
        modified: DAY_500,
        ..file(1000, &[])
    };
    tree.set_record(20, &state);
    let rec = tree.recs[20];
    look(Item {
        name: tree.names.get(rec.name),
        dir: rec.dir(),
        size: rec.size,
        day: rec.day,
        unsure: rec.unsure(),
    })
}

fn root_ref() -> u64 {
    parent_ref(ROOT)
}

/// A reference to folder `n`: the root has sequence number 5, the test's other folders 1.
fn parent_ref(n: u32) -> u64 {
    make_ref(n, if n == ROOT { 5 } else { 1 })
}

pub(crate) fn dir(seq: u16, names: &[(u32, &str)]) -> RecordState {
    RecordState {
        seq,
        dir: true,
        names: names.iter().map(|&(p, n)| (parent_ref(p), n.into())).collect(),
        ..RecordState::default()
    }
}

pub(crate) fn file(size: u64, names: &[(u32, &str)]) -> RecordState {
    RecordState {
        seq: 1,
        size,
        names: names.iter().map(|&(p, n)| (parent_ref(p), n.into())).collect(),
        ..RecordState::default()
    }
}

/// C:\Users\me\{a.txt 1000, docs\{b.pdf 10000, .hidden\c.pdf}}, C:\Data\big.bin 1000000.
pub(crate) fn sample() -> Tree {
    let mut tree = Tree::default();
    tree.set_record(ROOT, &dir(5, &[(ROOT, ".")]));
    tree.set_record(20, &dir(1, &[(ROOT, "Users")]));
    tree.set_record(21, &dir(1, &[(20, "me")]));
    tree.set_record(22, &file(1000, &[(21, "a.txt")]));
    tree.set_record(23, &dir(1, &[(21, "docs")]));
    tree.set_record(24, &file(10_000, &[(23, "b.pdf")]));
    tree.set_record(25, &dir(1, &[(23, ".hidden")]));
    tree.set_record(26, &file(5, &[(25, "c.pdf")]));
    tree.set_record(30, &dir(1, &[(ROOT, "Data")]));
    tree.set_record(31, &file(1_000_000, &[(30, "big.bin")]));
    tree
}

/// The paths below `scope` of what `test` finds there, sorted. Every search is also made in small parts, which must
/// add up to the same.
pub(crate) fn find(tree: &Tree, test: &Test, scope: u32, deep: bool) -> Vec<String> {
    let matcher = Matcher::new(test).unwrap();
    let search = Search {
        matcher: &matcher,
        scope,
        deep,
    };
    let whole = tree.search(&search, 0, usize::MAX, &|| false);
    assert_eq!(whole.next, None);
    let (mut parts, mut from) = (Vec::new(), Some(0));
    while let Some(at) = from {
        let part = tree.search(&search, at, 0, &|| false);
        parts.extend(part.names);
        from = part.next;
    }
    assert_eq!(parts, whole.names);
    let mut paths = Paths::new(tree, scope);
    let mut found: Vec<String> = whole
        .names
        .into_iter()
        .map(|named| wtf8::lossy(paths.of(named).unwrap()).into_owned())
        .collect();
    found.sort();
    found
}

/// What the whole drive has with `word` in its name.
pub(crate) fn found(tree: &Tree, word: &str) -> Vec<String> {
    find(tree, &Test::Word(word.into()), ROOT, true)
}

fn everything(tree: &Tree) -> Vec<String> {
    find(tree, &Test::anything(), ROOT, true)
}

#[test]
fn a_name_that_isnt_valid_unicode_is_kept_and_never_ruled_out() {
    let mut tree = sample();
    let wide = |text: &str, surrogate: u16| {
        let mut units: Vec<u16> = text.encode_utf16().collect();
        units.insert(2, surrogate);
        Wtf8Buf::from_wide(&units)
    };
    // Users\Fo\u{dc00}lder\Fi\u{d800}le.txt
    let (folder, name) = (wide("Folder", 0xDC00), wide("File.txt", 0xD800));
    let named = |parent, name: &Wtf8Buf| vec![(parent_ref(parent), name.clone())];
    tree.set_record(
        40,
        &RecordState {
            names: named(20, &folder),
            ..dir(1, &[])
        },
    );
    let state = RecordState {
        names: named(40, &name),
        ..file(5, &[])
    };
    tree.set_record(41, &state);
    let named = tree.names_of(41).next().unwrap();
    let kept = tree.names.get(named.name);
    assert_eq!((kept.bytes, kept.loose, kept.folded), (name.as_bytes(), true, None));
    let mut paths = Paths::new(&tree, ROOT);
    assert_eq!(
        paths.of(named).unwrap(),
        [b"Users\\".as_slice(), folder.as_bytes(), b"\\", name.as_bytes()].concat()
    );
    assert!(
        found(&tree, "nothing like it")
            .iter()
            .any(|path| path.contains("le.txt"))
    );
    // The same name again stays where it is.
    tree.set_record(41, &state);
    assert_eq!(tree.names_of(41).collect::<Vec<_>>(), [named]);
}

#[test]
fn searches_below_a_folder_or_right_inside_it() {
    let tree = sample();
    let pdf = Test::Like("*.pdf".into());
    assert_eq!(
        find(&tree, &pdf, ROOT, true),
        [r"Users\me\docs\.hidden\c.pdf", r"Users\me\docs\b.pdf"]
    );
    assert_eq!(find(&tree, &pdf, 23, true), [r".hidden\c.pdf", "b.pdf"]);
    assert_eq!(find(&tree, &pdf, 23, false), ["b.pdf"]);
    assert_eq!(find(&tree, &pdf, 30, true), Vec::<String>::new());
    assert_eq!(find(&tree, &Test::anything(), 21, false), ["a.txt", "docs"]);
    assert_eq!(find(&tree, &Test::Folder, ROOT, false), ["Data", "Users"]);
    assert_eq!(
        find(&tree, &Test::Size(1000, 10_000), ROOT, true),
        [r"Users\me\a.txt", r"Users\me\docs\b.pdf"]
    );
    // Neither the searched folder itself nor the root is found in itself.
    assert_eq!(find(&tree, &Test::Word("docs".into()), 23, true), Vec::<String>::new());
    assert_eq!(tree.folder(make_ref(23, 1)), Some(23));
    assert_eq!(tree.folder(make_ref(23, 2)), None, "another folder took its place");
    assert_eq!(tree.folder(make_ref(22, 1)), None, "a file");
    assert_eq!(tree.folder(make_ref(4000, 1)), None);
}

/// A tree of files with these names, a hundred to a folder: more of them than one task of a search looks at.
fn many_files(names: impl Iterator<Item = String>) -> Tree {
    let mut builder = Builder::new(50_000);
    let (mut n, mut folder) = (FIRST_USER_RECORD, ROOT);
    for (i, name) in names.enumerate() {
        if i % 100 == 0 {
            folder = n;
            builder.record(folder, 1, true, 1);
            builder.name(folder, root_ref(), &format!("d{}", i / 100).into());
            n += 1;
        }
        builder.record(n, 1, false, 2);
        builder.name(n, parent_ref(folder), &name.into());
        n += 1;
    }
    builder.finish()
}

/// What `run` returns on a pool of one thread, where a search's tasks run one after another.
fn on_one_thread<T: Send>(run: impl FnOnce() -> T + Send) -> T {
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    pool.install(run)
}

#[test]
fn a_part_of_a_search_ends_early_and_says_where_the_rest_begins() {
    let tree = many_files((0..40_000).map(|n| format!("report {n}.txt")));
    let matcher = Matcher::new(&Test::Word("report".into())).unwrap();
    let search = Search {
        matcher: &matcher,
        scope: ROOT,
        deep: true,
    };
    let all = tree.search(&search, 0, usize::MAX, &|| false);
    assert_eq!((all.names.len(), all.names.is_sorted(), all.next), (40_000, true, None));
    for enough in [0, 10, 20_000, 39_999] {
        let part = tree.search(&search, 0, enough, &|| false);
        assert!(
            part.names.len() > enough.min(39_999),
            "{enough}: {} found",
            part.names.len()
        );
        assert_eq!(
            part.names,
            all.names[..part.names.len()],
            "the first ones, in the same order"
        );
        let rest = part.next.map_or(
            Found {
                names: vec![],
                next: None,
            },
            |at| tree.search(&search, at, usize::MAX, &|| false),
        );
        assert_eq!([part.names, rest.names].concat(), all.names);
    }
    let part = on_one_thread(|| tree.search(&search, 0, 10, &|| false));
    assert!(
        part.next.is_some(),
        "the names after the first task's were not looked at"
    );
    let past = tree.search(&search, u32::MAX, 10, &|| false);
    assert_eq!(
        past,
        Found {
            names: vec![],
            next: None
        }
    );
}

#[test]
fn a_search_gives_up_inside_a_chunk_not_only_between_them() {
    let tree = many_files((0..600).map(|n| format!("file {n}.txt")));
    let matcher = Matcher::new(&Test::Word("file".into())).unwrap();
    let search = Search {
        matcher: &matcher,
        scope: ROOT,
        deep: true,
    };
    let asked = AtomicUsize::new(0);
    let found = on_one_thread(|| {
        tree.search(&search, 0, usize::MAX, &|| {
            asked.fetch_add(1, Ordering::Relaxed);
            false
        })
    });
    assert_eq!(found.names.len(), 600);
    assert!(
        asked.load(Ordering::Relaxed) > 1,
        "gone is asked again inside one chunk of names"
    );
}

#[test]
fn what_is_in_no_folder_is_not_found() {
    let mut tree = sample();
    // The folder is gone, or was never there.
    tree.set_record(60, &file(1, &[(25, "stale.txt"), (4000, "stale too.txt")]));
    assert_eq!(found(&tree, "stale"), [r"Users\me\docs\.hidden\stale.txt"]);
    tree.remove_record(25);
    // A name in NTFS metadata ($Extend is record 11).
    tree.set_record(61, &file(1, &[(11, "$Quota")]));
    assert_eq!(found(&tree, "stale"), Vec::<String>::new());
    assert_eq!(found(&tree, "quota"), Vec::<String>::new());
}

#[test]
fn a_folder_as_deep_as_a_path_allows_is_searched() {
    let mut tree = sample();
    let deepest = 100 + 16_000;
    for n in 100..deepest {
        tree.set_record(n, &dir(1, &[(if n == 100 { ROOT } else { n - 1 }, "d")]));
    }
    tree.set_record(deepest, &file(1, &[(deepest - 1, "deep.txt")]));
    let deep = found(&tree, "deep.txt");
    assert_eq!(deep, [format!("{}deep.txt", r"d\".repeat(16_000))]);
    // Two folders that are each in the other hang nowhere, and end the climb.
    tree.set_record(50, &dir(1, &[(51, "a")]));
    tree.set_record(51, &dir(1, &[(50, "b")]));
    tree.set_record(52, &file(1, &[(50, "in a knot.txt")]));
    assert_eq!(found(&tree, "knot"), Vec::<String>::new());
}

#[test]
fn a_folder_made_again_keeps_what_is_made_in_it() {
    // docs (23) goes with everything in it and is made again at once, with b.pdf in it: NTFS gives the new docs b.pdf's old
    // record (24), and the new b.pdf docs' old one (23). In whatever order the two are read, b.pdf is in docs.
    let docs = RecordState {
        seq: 2,
        ..dir(2, &[(21, "docs")])
    };
    let pdf = RecordState {
        seq: 2,
        names: vec![(make_ref(24, 2), "b.pdf".into())],
        ..file(10_000, &[])
    };
    let batch = [(23, Some(&pdf)), (24, Some(&docs)), (25, None), (26, None)];
    for turn in 0..4 {
        let mut tree = sample();
        for at in 0..4 {
            match batch[(turn + at) % 4] {
                (n, Some(state)) => tree.set_record(n, state),
                (n, None) => tree.remove_record(n),
            }
        }
        assert_eq!(found(&tree, ".pdf"), [r"Users\me\docs\b.pdf"], "{turn}");
        assert_eq!(tree.folder(make_ref(23, 1)), None);
        assert_eq!(tree.folder(make_ref(24, 2)), Some(24));
    }
}

/// What the folders say of a file can differ from its record while a program has it open, and in the folders of its other
/// names after that. No size and no date rules out a file of which that may be so.
#[test]
fn a_file_whose_folder_may_know_another_size_is_never_ruled_out_by_it() {
    let mut tree = sample();
    let small = Test::All(vec![Test::Word("log".into()), Test::Size(0, 10)]);
    let old = Test::All(vec![Test::Word("log".into()), Test::Modified(0, 1)]);
    let mut is_found = |names: &[(u32, &str)], change: Change| {
        let state = RecordState {
            change,
            modified: DAY_500,
            ..file(1 << 30, names)
        };
        tree.set_record(50, &state);
        let [by_size, by_date] = [&small, &old].map(|test| find(&tree, test, ROOT, true).len());
        assert_eq!(by_size, by_date);
        by_size
    };
    let change = |open, written| Change {
        open,
        written,
        ..Change::default()
    };
    let linked = Change {
        linked: true,
        ..Change::default()
    };
    let (one, two) = (&[(21, "a.log")][..], &[(21, "a.log"), (30, "b.log")][..]);
    assert_eq!(
        is_found(one, change(false, false)),
        0,
        "its own size and date rule it out"
    );
    assert_eq!(is_found(one, change(true, true)), 1, "open");
    assert_eq!(is_found(one, change(false, true)), 0, "closed, and its folder knows");
    assert_eq!(is_found(two, change(false, false)), 0, "linked, and both folders know");
    assert_eq!(is_found(two, change(true, true)), 2);
    assert_eq!(is_found(two, change(false, true)), 2, "written through one name");
    assert_eq!(
        is_found(two, change(false, false)),
        2,
        "and the other folder still doesn't know"
    );
    assert_eq!(
        is_found(one, linked),
        1,
        "one name is gone, and the other's folder still doesn't know"
    );
    assert_eq!(is_found(one, change(false, true)), 0, "written through the name it has");
    assert_eq!(is_found(two, linked), 0, "linked long after it was closed");
    // The index can be behind: the name is gone already when it hears that the file was written.
    assert_eq!(is_found(one, change(false, true)), 1);
    assert_eq!(is_found(one, linked), 1);
    assert_eq!(is_found(one, change(false, true)), 0);
    assert_eq!(is_found(one, linked), 0, "it lost a name that was told all");
    // What the journal said before the drive was read counts the same.
    tree.note(50, change(true, false));
    assert_eq!(find(&tree, &small, ROOT, true).len(), 1);
    tree.note(50, change(false, true));
    assert_eq!(find(&tree, &small, ROOT, true).len(), 0);
    tree.note(4000, change(true, true));
    // A folder has no size, and another file in the record starts anew.
    tree.set_record(50, &file(5, two));
    tree.note(50, change(false, true));
    let other = RecordState {
        seq: 2,
        ..file(1 << 30, two)
    };
    assert_eq!(find(&tree, &small, ROOT, true).len(), 2);
    tree.set_record(50, &other);
    assert_eq!(find(&tree, &small, ROOT, true).len(), 0);
}

#[test]
fn builder_links_names_once_all_records_are_known() {
    let mut builder = Builder::new(32);
    // A damaged extension record naming a base record far past the scan is ignored, not made room for.
    builder.name(1 << 30, make_ref(20, 1), &"far.txt".into());
    builder.size(1 << 30, 1);
    // Children before their folder, and a name from an extension record.
    builder.record(30, 1, false, DAY_500);
    builder.size(30, 300);
    builder.name(30, make_ref(20, 1), &"late.txt".into());
    builder.record(20, 1, true, 0);
    builder.name(20, root_ref(), &"Folder".into());
    builder.record(ROOT, 5, true, 0);
    builder.name(ROOT, root_ref(), &".".into());
    builder.name(31, make_ref(20, 1), &"never-used.txt".into());
    builder.name(31, make_ref(20, 1), &"nor-its-second.txt".into());
    builder.name(3, root_ref(), &"$LogFile".into());
    let tree = builder.finish();
    assert_eq!(everything(&tree), ["Folder", r"Folder\late.txt"]);
    assert_eq!((tree.stats().files, tree.stats().folders), (1, 1));
    let exactly = Test::All(vec![Test::Size(300, 300), Test::Modified(DAY_500, DAY_500)]);
    assert_eq!(find(&tree, &exactly, ROOT, true), [r"Folder\late.txt"]);
}

/// A drive as a test imagines it: each record's state, whatever the index makes of it.
#[derive(Default)]
struct Model(BTreeMap<u32, RecordState>);

impl Model {
    /// The path of each name on the drive, found without the index.
    fn paths(&self) -> Vec<String> {
        let folder = |mut n: u32| {
            let mut path = String::new();
            while n != ROOT {
                let (parent, name) = &self.0.get(&n)?.names[0];
                path = format!("{}\\{path}", wtf8::lossy(name.as_bytes()));
                n = num::index_u32(num::usize_from_u64(parent & 0xFFFF_FFFF));
            }
            Some(path)
        };
        let mut all: Vec<String> = self
            .0
            .values()
            .flat_map(|state| &state.names)
            .filter_map(|(parent, name)| {
                let parent = num::index_u32(num::usize_from_u64(parent & 0xFFFF_FFFF));
                Some(folder(parent)? + &wtf8::lossy(name.as_bytes()))
            })
            .collect();
        all.sort();
        all
    }
}

/// Random churn: files made, renamed, linked, moved and deleted, folders renamed and moved with all that is in them.
/// The index that follows it must hold what a new reading of the drive would, name for name.
#[test]
fn random_changes_leave_what_a_new_reading_would_find() {
    let mut next = random();
    let mut tree = Tree::default();
    let mut model = Model::default();
    tree.set_record(ROOT, &dir(5, &[]));
    let names = ["a.txt", "Ünï.txt", "报告.docx", "🙂", "long name of a file.pdf"];
    for round in 0..4000 {
        let n = 100 + num::index_u32(next(80));
        // Folders have the low numbers, and each is in a lower one, so none is in itself.
        let parent = |next: &mut dyn FnMut(usize) -> usize, below: u32| {
            let folder = 100 + num::index_u32(next(30));
            if folder < below && model_has(&model, folder) {
                folder
            } else {
                ROOT
            }
        };
        let state = if n < 130 {
            let parent = parent(&mut next, n);
            Some(dir(1, &[(parent, &format!("folder {n} {}", next(3)))]))
        } else if next(4) == 0 {
            None
        } else {
            let links: Vec<(u32, String)> = (0..=next(2))
                .map(|i| {
                    (
                        parent(&mut next, u32::MAX),
                        format!("{n} {i} {}", names[next(names.len())]),
                    )
                })
                .collect();
            let links: Vec<(u32, &str)> = links.iter().map(|(p, s)| (*p, s.as_str())).collect();
            Some(file(next(10_000) as u64, &links))
        };
        match state {
            Some(state) => {
                tree.set_record(n, &state);
                model.0.insert(n, state);
            }
            None => {
                tree.remove_record(n);
                model.0.remove(&n);
            }
        }
        if round % 100 == 0 {
            assert_eq!(everything(&tree), model.paths(), "round {round}");
        }
    }
    let mut builder = Builder::new(200);
    for (&n, state) in &model.0 {
        builder.record(n, state.seq, state.dir, state.modified);
        builder.size(n, state.size);
        for (parent, name) in &state.names {
            builder.name(n, *parent, name);
        }
    }
    let scanned = builder.finish();
    let before = everything(&tree);
    assert_eq!(everything(&scanned), before);
    let arena = tree.names.len();
    tree.compact();
    assert!(tree.names.len() < arena);
    assert_eq!(everything(&tree), before);
    let (stats, again) = (tree.stats(), scanned.stats());
    assert_eq!((stats.files, stats.folders), (again.files, again.folders));
}

fn model_has(model: &Model, folder: u32) -> bool {
    model.0.contains_key(&folder)
}

#[test]
fn records_take_12_bytes() {
    assert_eq!((size_of::<Rec>(), size_of::<Named>()), (12, 12));
    let tree = sample();
    for rec in &tree.recs {
        assert_eq!(Rec::from_bytes(rec.to_bytes()), *rec);
    }
    // NTFS raises the sequence number by one when it gives a record to another file.
    let docs = tree.recs[23];
    assert!(docs.is(1) && (2..30).all(|seq| !docs.is(seq)));
}

#[test]
fn a_name_in_no_folder_is_answered_not_a_panic() {
    let tree = Tree::default();
    assert_eq!(tree.names_of(0).count() + tree.names_of(NONE).count(), 0);
    let named = Named {
        rec: 3,
        parent: 4,
        name: 0,
    };
    assert_eq!(Paths::new(&tree, ROOT).of(named), None);
}

/// Names fill one piece after another, and none lies across two.
#[test]
fn names_past_a_piece_are_kept() {
    let mut tree = sample();
    let name = |n: u32| format!("{n} {}", "long ".repeat(40));
    let files = num::index_u32(2 * SEGMENT / 200);
    for n in 100..100 + files {
        tree.set_record(n, &file(1, &[(21, &name(n))]));
    }
    assert!(tree.names.segments().len() >= 3);
    for n in 100..100 + files {
        let named = tree.names_of(n).next().unwrap();
        assert_eq!(tree.names.get(named.name).bytes, name(n).as_bytes());
    }
    let every = everything(&tree);
    let again = Tree::from_saved(
        tree.recs.clone(),
        tree.further.iter().copied().collect(),
        tree.names.segments().to_vec(),
    );
    assert_eq!(everything(&again.unwrap()), every);
    // Most of them go, and the pieces with them.
    for n in 200..100 + files {
        tree.remove_record(n);
    }
    assert!(tree.needs_compact());
    tree.compact();
    assert_eq!(tree.names.segments().len(), 1);
    assert_eq!(everything(&tree).len(), every.len() - (files as usize - 100));
}

#[test]
fn files_with_the_same_name_share_it() {
    let mut tree = sample();
    tree.set_record(40, &file(1, &[(23, "a.txt")]));
    tree.set_record(41, &file(1, &[(30, "a.txt"), (21, "Ünï.txt")]));
    tree.set_record(42, &file(1, &[(23, "Ünï.txt")]));
    let every = everything(&tree);
    let arena = tree.names.len();
    tree.compact();
    assert_eq!(
        arena - tree.names.len(),
        2 * (2 + "a.txt".len()) + 2 + "Ünï.txt".len() + 2 + fold::name("Ünï.txt").unwrap().len()
    );
    assert_eq!(everything(&tree), every);
    assert_eq!(found(&tree, "ünï"), [r"Users\me\docs\Ünï.txt", r"Users\me\Ünï.txt"]);
    // Back from a snapshot, a shared name counts once…
    let further = tree.further.iter().copied().collect();
    let mut tree = Tree::from_saved(tree.recs.clone(), further, tree.names.segments().to_vec()).unwrap();
    assert_eq!(tree.garbage, 0);
    // …and a file going leaves the name to the others.
    tree.remove_record(40);
    tree.compact();
    assert_eq!(found(&tree, "a.txt"), [r"Data\a.txt", r"Users\me\a.txt"]);
    // Many different names: the table grows.
    let mut builder = Builder::new(20_000);
    builder.record(20, 1, true, 0);
    builder.name(20, root_ref(), &"Folder".into());
    for n in 21..20_000u32 {
        builder.record(n, 1, false, 0);
        builder.name(n, make_ref(20, 1), &format!("{}.txt", n % 7_000).into());
    }
    let tree = builder.finish();
    assert_eq!(
        tree.names.len(),
        2 + "Folder".len() + (0..7_000).map(|n| 2 + format!("{n}.txt").len()).sum::<usize>()
    );
    assert_eq!(found(&tree, "6999.txt"), [r"Folder\6999.txt"; 2]);
}

#[test]
fn records_and_names_take_what_they_need() {
    let mut builder = Builder::new(101_000);
    for n in 20..1_020u32 {
        builder.record(n, 1, true, 0);
        builder.name(n, root_ref(), &format!("folder {n}").into());
    }
    for n in 1_020..101_000u32 {
        builder.record(n, 1, false, 0);
        builder.size(n, 100);
        builder.name(
            n,
            make_ref(20 + n % 1_000, 1),
            &format!("file {}.txt", n % 5_000).into(),
        );
    }
    let mut tree = builder.finish();
    // 12 bytes a record, and one piece of names.
    let memory = tree.stats().memory;
    assert_eq!(memory, 101_000 * 12 + SEGMENT as u64);
    assert_eq!(found(&tree, "file 4999.txt").len(), 20);
    // New records past the end of the MFT, new names: what the journal brings after a scan.
    for n in 101_000..101_100u32 {
        tree.set_record(n, &file(1, &[(20, &format!("new {n}.txt"))]));
    }
    let after = tree.stats().memory;
    assert_eq!(after, memory + 4096 * 12);
}
