//! What an index takes and how fast it is searched. These are measurements, not checks, and they print counts and times
//! alone. Run one with `cargo test --release --features rehearsal --lib measure::made_up -- --ignored --nocapture`.

use super::*;
use crate::win::private_bytes;
use std::time::Instant;

/// One name of a drive that is to be measured.
#[derive(Clone, Copy)]
struct Item {
    number: u32,
    parent: u32,
    dir: bool,
    size: u64,
    modified: i64,
    /// Where its name is in `Drive::text`.
    name: (usize, usize),
}

/// A drive as a scan would give it, name by name in the order of its records.
#[derive(Default)]
struct Drive {
    items: Vec<Item>,
    text: Vec<u8>,
}

impl Drive {
    fn push(&mut self, item: Item, name: &str) {
        let at = self.text.len();
        self.text.extend_from_slice(name.as_bytes());
        self.items.push(Item {
            name: (at, self.text.len()),
            ..item
        });
    }

    fn build(&self) -> Tree {
        let records = self.items.last().map_or(0, |item| item.number as usize + 1);
        let mut builder = Builder::new(records);
        let mut last = NONE;
        for item in &self.items {
            if item.number != last {
                builder.record(item.number, 1, item.dir, item.modified);
                builder.size(item.number, item.size);
                last = item.number;
            }
            let name = std::str::from_utf8(&self.text[item.name.0..item.name.1]).unwrap();
            builder.name(item.number, parent_ref(item.parent), &name.into());
        }
        builder.finish()
    }

    /// Prints the shape of the drive, for one like it to be made up.
    fn describe(&self) {
        let mut different = std::collections::HashSet::new();
        let (mut letters, mut stored, mut folders, mut wide, mut more) = (0, 0, 0, 0, 0);
        let mut last = NONE;
        for item in &self.items {
            let name = &self.text[item.name.0..item.name.1];
            letters += name.len();
            wide += usize::from(!name.is_ascii());
            if different.insert(name) {
                stored += name.len();
            }
            more += usize::from(item.number == last);
            folders += usize::from(item.dir);
            last = item.number;
        }
        let (names, records) = (self.items.len(), self.items.last().map_or(0, |item| item.number + 1));
        println!(
            "{names} names of {records} records: {folders} folders, {more} further names, {wide} not ASCII; {:.1} bytes a \
             name, {} different ones of {:.1}",
            letters as f64 / names as f64,
            different.len(),
            stored as f64 / different.len() as f64
        );
        let used: std::collections::BTreeSet<u32> = self.items.iter().map(|item| item.number).collect();
        for block in [16, 64, 256, 1024, 4096, 16_384] {
            let blocks: std::collections::BTreeSet<u32> = used.iter().map(|n| n / block).collect();
            print!("  in blocks of {block}: {} records;", blocks.len() * block as usize);
        }
        println!(" {} in use", used.len());
    }
    fn measure(&self) {
        self.describe();
        let before = private_bytes().0;
        let start = Instant::now();
        let tree = self.build();
        let (built, after) = (start.elapsed(), private_bytes().0);
        let stats = tree.stats();
        let items = (stats.files + stats.folders) as f64;
        let mb = |bytes: usize| bytes as f64 / 1_048_576.0;
        println!(
            "{items} files and folders: {:.1} MB, {:.1} bytes each; the process took {:.1} MB more; built in {built:.1?}",
            mb(stats.memory as usize),
            stats.memory as f64 / items,
            mb(after.saturating_sub(before)),
        );
        println!("  {}", tree.parts());
        for (what, test) in [
            ("a common word", Test::Word("report".into())),
            ("no match", Test::Word("qzxvjkwq".into())),
            ("a word with an accent", Test::Word("données".into())),
            ("*.dll", Test::Like("*.dll".into())),
            ("larger than 100 MB", Test::Size(100 << 20, u64::MAX)),
            ("everything", Test::anything()),
        ] {
            let matcher = Matcher::new(&test).unwrap();
            let search = Search {
                matcher: &matcher,
                scope: ROOT,
                deep: true,
            };
            let mut times: Vec<_> = (0..15)
                .map(|_| {
                    let start = Instant::now();
                    let found = tree.search(&search, 0, usize::MAX, &|| false).names.len();
                    (start.elapsed(), found)
                })
                .collect();
            times.sort();
            println!("  {what}: {} found in {:.1?} (median of 15)", times[7].1, times[7].0);
        }
        // As the service answers: the whole drive to three programs at once, and what the process still holds after it.
        let index = tree.stats().memory as usize;
        let engine = crate::engine::Engine::with_trees([('T', 7, tree)]);
        let request = crate::proto::SearchRequest {
            folder: crate::proto::Place {
                drive: 'T',
                serial: 7,
                folder: root_ref(),
            },
            deep: true,
            test: Test::anything(),
        };
        let besides = || mb((private_bytes().0 - before).saturating_sub(index));
        print!("  besides the index: {:.1} MB after the searches", besides());
        crate::win::give_back();
        println!(", {:.1} given back", besides());
        let start = Instant::now();
        std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| {
                    for _ in 0..3 {
                        engine.search(&request, &mut std::io::sink(), &|| false).unwrap();
                    }
                });
            }
        });
        println!(
            "  everything sent nine times in {:.1?}; {:.1} MB besides the index",
            start.elapsed(),
            besides(),
        );
        let start = Instant::now();
        crate::win::give_back();
        println!(
            "  given back once more: {:.1} MB, in {:.1?}",
            besides(),
            start.elapsed()
        );
    }
}

/// Three million names, a third of them different, about one in thirty with other letters than ASCII.
#[test]
#[ignore = "a measurement, not a check"]
fn made_up() {
    const FILES: u32 = 3_000_000;
    let mut next = random();
    let words = [
        "report", "image", "module", "index", "readme", "kernel", "photo", "données", "setup", "config", "système",
        "test", "报告", "main", "resource", "draft",
    ];
    let mut drive = Drive::default();
    for number in 100..FILES + 100 {
        // A folder to every six files, each in one of the folders before it.
        let parent = if number < 200 {
            ROOT
        } else {
            (100 + num::index_u32(next(number as usize - 100))) / 7 * 7 + 2
        };
        let name = format!(
            "{}_{}.{}",
            words[next(words.len())],
            next(200_000),
            ["dll", "txt", "js"][next(3)]
        );
        let item = Item {
            number,
            parent: if parent < 100 || parent >= number { ROOT } else { parent },
            dir: number % 7 == 2,
            size: next(1 << 20) as u64,
            modified: i64::from(number),
            name: (0, 0),
        };
        drive.push(item, &name);
    }
    drive.measure();
}

/// The shape of the system drive of a PC that programs are written on: 4.5 million files and folders in 7.7 million records,
/// nearly a quarter of them folders, a name in ten a further one, and a third of all names long and only there once.
#[test]
#[ignore = "a measurement, not a check"]
fn like_a_system_drive() {
    let mut next = random();
    let mut drive = Drive::default();
    let mut folders = vec![ROOT];
    let mut number = 100;
    let name = |next: &mut dyn FnMut(usize) -> usize| {
        if next(3) == 0 {
            format!("component_{:016x}_{:06}.dll", next(1 << 60), next(1_000_000))
        } else {
            format!("{}_{}.txt", ["report", "index", "module", "main"][next(4)], next(3000))
        }
    };
    for _ in 0..4_500_000 {
        // Files that were deleted left gaps everywhere.
        number += 1 + if next(100) < 36 { 1 + num::index_u32(next(3)) } else { 0 };
        let dir = next(100) < 23;
        let mut item = Item {
            number,
            parent: folders[next(folders.len())],
            dir,
            size: next(1 << 20) as u64,
            modified: DAY_500,
            name: (0, 0),
        };
        drive.push(item, &name(&mut next));
        if dir {
            folders.push(number);
        } else if next(7) == 0 {
            item.parent = folders[next(folders.len())];
            drive.push(item, &name(&mut next));
        }
    }
    drive.measure();
}

/// Every folder of `RSEXPLORER_MEASURE_INDEX` that this user may read, such as `C:\`, with the numbers its files really
/// have. Read as any program reads folders, not from the drive itself. Nothing of it is printed but counts.
#[test]
#[ignore = "a measurement, not a check: set RSEXPLORER_MEASURE_INDEX"]
#[cfg(feature = "rehearsal")]
fn real_folders() {
    use rayon::prelude::*;
    use std::os::windows::ffi::OsStringExt;
    let top = std::path::PathBuf::from(std::env::var_os("RSEXPLORER_MEASURE_INDEX").unwrap());
    let number = |reference: u64| u32::try_from(reference & 0xFFFF_FFFF_FFFF).unwrap();
    let mut found: Vec<(Item, Box<str>)> = Vec::new();
    let mut level = vec![(top, ROOT)];
    while !level.is_empty() {
        let lists: Vec<_> = level
            .par_iter()
            .map(|(path, parent)| {
                let (mut items, mut below) = (Vec::new(), Vec::new());
                for entry in crate::win::list(path).unwrap_or_default() {
                    let dir = entry.attributes & 0x10 != 0;
                    let item = Item {
                        number: number(entry.reference),
                        parent: *parent,
                        dir,
                        size: entry.size,
                        modified: entry.modified,
                        name: (0, 0),
                    };
                    if dir && entry.attributes & 0x400 == 0 {
                        below.push((path.join(std::ffi::OsString::from_wide(&entry.name)), item.number));
                    }
                    items.push((item, String::from_utf16_lossy(&entry.name).into_boxed_str()));
                }
                (items, below)
            })
            .collect();
        level = Vec::new();
        for (items, below) in lists {
            found.extend(items);
            level.extend(below);
        }
    }
    found.sort_by_key(|(item, _)| item.number);
    let mut drive = Drive::default();
    for (item, name) in found {
        drive.push(item, &name);
    }
    drive.measure();
}
