//! Measures the running service and compares its answers with the folders themselves. `Test-SearchIndex.ps1` runs it.
//!
//! ```text
//! measure report SCRATCH [--pipe NAME FOLDER]   every indexed drive, or one folder of a rehearsal
//! measure serve FOLDER NAME                     a stand-in for the service, until its input ends
//! ```
//!
//! It prints counts and times. It never prints or writes the name of a file or folder.

use rsexplorer_index::{Answer, DriveState, Hit, Index, Source, Test, rehearsal};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

const REPARSE_POINT: u32 = 0x400;
const DIRECTORY: u32 = 0x10;

/// How long a drive may take to be read.
const INDEXED_WITHIN: Duration = Duration::from_secs(600);

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let args: Vec<&OsStr> = args.iter().map(OsString::as_os_str).collect();
    let done = match args.as_slice() {
        [serve, folder, pipe] if *serve == "serve" => serve_until_told(Path::new(folder), &pipe.to_string_lossy()),
        [report, scratch] if *report == "report" => measure(&Index::default(), Path::new(scratch), None),
        [report, scratch, flag, pipe, folder] if *report == "report" && *flag == "--pipe" => measure(
            &Index::at(&pipe.to_string_lossy()),
            Path::new(scratch),
            Some(Path::new(folder)),
        ),
        _ => Err(io::Error::other(
            "measure report SCRATCH [--pipe NAME FOLDER], or measure serve FOLDER NAME",
        )),
    };
    match done {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(2),
        Err(e) => {
            // The errors of this program and of Windows name no file.
            eprintln!("measure: {e}");
            ExitCode::FAILURE
        }
    }
}

fn serve_until_told(folder: &Path, pipe: &str) -> io::Result<bool> {
    let _rehearsal = rehearsal::start(folder, pipe)?;
    io::stdin().read_to_end(&mut Vec::new())?;
    Ok(true)
}

/// Measures everything and says whether every answer was right.
///
/// # Errors
///
/// When the service can't be asked, or the scratch folder can't be written to.
fn measure(index: &Index, scratch: &Path, folder: Option<&Path>) -> io::Result<bool> {
    let drives = ready(index)?;
    // One folder of a rehearsal, or each drive that answers.
    let places: Vec<PathBuf> = folder.map_or_else(
        || drives.iter().map(|drive| PathBuf::from(format!(r"{drive}\"))).collect(),
        |folder| vec![folder.to_owned()],
    );
    for (n, place) in places.iter().enumerate() {
        println!("Searches of all of place {} (median of 9)", n + 1);
        search_times(index, place)?;
    }
    println!("A file in a new folder, 50 times");
    let mut right = changes(index, scratch)?;
    for (n, place) in places.iter().enumerate() {
        println!("Place {} compared with its folders", n + 1);
        right &= compare(index, place)?;
    }
    println!(
        "{}",
        if right {
            "Every answer was right."
        } else {
            "SOME ANSWERS WERE WRONG."
        }
    );
    Ok(right)
}

/// Waits until every drive has been read, and says what each index holds.
fn ready(index: &Index) -> io::Result<Vec<String>> {
    let started = Instant::now();
    let status = loop {
        let status = index.status();
        let waiting = match &status {
            Ok(status) => {
                status.drives.iter().any(|drive| drive.state == DriveState::Reading) || status.drives.is_empty()
            }
            Err(_) => started.elapsed() < Duration::from_secs(30),
        };
        if !waiting || started.elapsed() > INDEXED_WITHIN {
            break status?;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    println!(
        "Service {}, every drive read {:.1} s after it was asked",
        status.version,
        started.elapsed().as_secs_f64()
    );
    let mut ready = Vec::new();
    for drive in status.drives {
        if drive.state != DriveState::Ready {
            println!("  {} is not indexed", drive.drive);
            continue;
        }
        let items = drive.files + drive.folders;
        println!(
            "  {} {} files, {} folders, read in {:.0} ms{}, {:.1} MB, {:.1} bytes each, {} records unread",
            drive.drive,
            drive.files,
            drive.folders,
            drive.built_in,
            if drive.from_snapshot { " from its snapshot" } else { "" },
            megabytes(drive.memory),
            as_f64(drive.memory) / as_f64(items.max(1)),
            drive.unread,
        );
        ready.push(drive.drive);
    }
    Ok(ready)
}

#[expect(clippy::cast_precision_loss, reason = "to be shown with one digit")]
fn as_f64(n: u64) -> f64 {
    n as f64
}

fn megabytes(bytes: u64) -> f64 {
    as_f64(bytes) / 1_048_576.0
}

/// Searches, and fails when the index doesn't answer.
fn ask(index: &Index, folder: &Path, deep: bool, test: &Test, each: &mut dyn FnMut(Hit)) -> io::Result<()> {
    match index.search(folder, deep, test, &AtomicBool::new(false), each) {
        Answer::Complete => Ok(()),
        Answer::Elsewhere(why) => Err(io::Error::other(format!("the index doesn't answer: {why}"))),
    }
}

fn search_times(index: &Index, folder: &Path) -> io::Result<()> {
    let pictures = ["jpg", "jpeg", "png", "gif", "bmp", "webp", "heic"].map(String::from);
    for (what, test) in [
        ("a common word", Test::Word("report".into())),
        ("no match", Test::Word("qzxvjkwq".into())),
        ("a wildcard", Test::Like("*.dll".into())),
        ("pictures", Test::Extension(pictures.into())),
        ("larger than 100 MB", Test::Size(100 << 20, u64::MAX)),
        ("everything", Test::anything()),
    ] {
        let mut times = Vec::new();
        let mut count = 0;
        for _ in 0..9 {
            let started = Instant::now();
            let mut first = None;
            count = 0;
            ask(index, folder, true, &test, &mut |_| {
                first.get_or_insert_with(|| started.elapsed());
                count += 1;
            })?;
            times.push((started.elapsed(), first));
        }
        times.sort();
        let (all, first) = times[4];
        let first = first.map_or_else(String::new, |first| format!(", the first after {first:.1?}"));
        println!("  {what}: {count} candidates in {all:.1?}{first}");
    }
    Ok(())
}

/// Makes, renames and deletes a file, and searches for it right after each.
fn changes(index: &Index, scratch: &Path) -> io::Result<bool> {
    const ROUNDS: usize = 50;
    let folder = scratch.join("rsexplorer-measure");
    fs::create_dir_all(&folder)?;
    /// What it is called, how it is done, and the names that are there and not there after it.
    type Step = (&'static str, fn(&Path) -> io::Result<()>, &'static str, &'static str);
    let steps: [Step; 3] = [
        (
            "new",
            |folder| fs::write(folder.join("made.tmp"), "x"),
            "made.tmp",
            "renamed.tmp",
        ),
        (
            "renamed",
            |folder| fs::rename(folder.join("made.tmp"), folder.join("renamed.tmp")),
            "renamed.tmp",
            "made.tmp",
        ),
        (
            "deleted",
            |folder| fs::remove_file(folder.join("renamed.tmp")),
            "",
            "renamed.tmp",
        ),
    ];
    let mut times: [Vec<Duration>; 3] = Default::default();
    let mut late = [0; 3];
    for _ in 0..ROUNDS {
        for (n, (_, change, there, gone)) in steps.iter().enumerate() {
            change(&folder)?;
            let started = Instant::now();
            loop {
                let mut names = Vec::new();
                ask(index, scratch, true, &Test::Like("*e*.tmp".into()), &mut |hit| {
                    if hit.path.starts_with("rsexplorer-measure") {
                        names.extend(hit.path.file_name().map(OsStr::to_owned));
                    }
                })?;
                let shown = (there.is_empty() || names.iter().any(|name| name == there))
                    && !names.iter().any(|name| name == gone);
                if shown || started.elapsed() > Duration::from_secs(10) {
                    times[n].push(started.elapsed());
                    break;
                }
                late[n] += 1;
            }
        }
    }
    fs::remove_dir_all(&folder)?;
    for (n, (what, ..)) in steps.iter().enumerate() {
        times[n].sort();
        println!(
            "  {what}: shown after {:.1?} (median), {:.1?} at most; {} searches came too early",
            times[n][ROUNDS / 2],
            times[n][ROUNDS - 1],
            late[n]
        );
    }
    // A search holds everything that happened before it, so the first one after each change must show it.
    Ok(late == [0; 3])
}

/// What a folder says of an item.
#[derive(Clone, Copy, PartialEq)]
struct Seen {
    dir: bool,
    size: u64,
}

/// Everything below a folder, by its path from there. Links are not followed.
#[derive(Default)]
struct Walk {
    items: HashMap<PathBuf, Seen>,
    /// Folders this user can't look into.
    closed: Vec<PathBuf>,
}

fn walk(top: &Path, from: &Path, deep: bool) -> Walk {
    let mut found = Walk::default();
    let mut folders = vec![from.to_owned()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = fs::read_dir(top.join(&folder)) else {
            found.closed.push(folder);
            continue;
        };
        for entry in entries.flatten() {
            let Ok(data) = entry.metadata() else { continue };
            let (path, dir) = (folder.join(entry.file_name()), data.file_attributes() & DIRECTORY != 0);
            if deep && dir && data.file_attributes() & REPARSE_POINT == 0 {
                folders.push(path.clone());
            }
            let size = if dir { 0 } else { data.file_size() };
            found.items.insert(path, Seen { dir, size });
        }
    }
    found
}

/// How an index and the folders differed.
#[derive(Default)]
struct Differences {
    compared: usize,
    /// In the folders and not in the index, though it was still there when the index was asked again.
    missed: usize,
    /// In the index and not on the drive.
    stale: usize,
    /// Files that a search for the size their folder tells would miss.
    ruled_out: usize,
    /// More such files, of which the index can't know it (`rehearsal::forgotten`).
    forgotten: usize,
    closed: usize,
    walked: Duration,
    asked: Duration,
}

/// Compares the index with a walk of the same folders, one top folder at a time.
fn compare(index: &Index, place: &Path) -> io::Result<bool> {
    let mut all = Differences::default();
    let mut tops = Vec::new();
    for entry in fs::read_dir(place)?.flatten() {
        if entry
            .metadata()
            .is_ok_and(|data| data.file_attributes() & (DIRECTORY | REPARSE_POINT) == DIRECTORY)
        {
            tops.push(PathBuf::from(entry.file_name()));
        }
    }
    compare_below(index, place, Path::new(""), false, &mut all)?;
    for top in &tops {
        compare_below(index, place, top, true, &mut all)?;
    }
    let mut wrong = 0;
    for (word, test) in [
        ("report", Test::Word("report".into())),
        (".txt", Test::Like("*.txt".into())),
        ("a", Test::Text("a".into())),
    ] {
        wrong += filtered(index, place, tops.first(), word, &test)?;
    }
    println!("  {} files and folders compared", all.compared);
    println!(
        "  {} missing from the index, {} in it and no longer there",
        all.missed, all.stale
    );
    println!(
        "  {} that a search for their size would miss, and {} whose folder is wrong since before the journal begins",
        all.ruled_out, all.forgotten
    );
    println!("  {wrong} differences in searches for names");
    println!("  {} folders are closed to this user and were left out", all.closed);
    println!("  the folders took {:.1?}, the index {:.1?}", all.walked, all.asked);
    Ok(all.missed == 0 && all.stale == 0 && all.ruled_out == 0 && wrong == 0)
}

fn compare_below(index: &Index, place: &Path, top: &Path, deep: bool, all: &mut Differences) -> io::Result<()> {
    let started = Instant::now();
    let walked = walk(place, top, deep);
    all.walked += started.elapsed();
    let started = Instant::now();
    let mut indexed = HashMap::new();
    let folder = place.join(top);
    if fs::read_dir(&folder).is_err() {
        all.closed += 1;
        return Ok(());
    }
    ask(index, &folder, deep, &Test::anything(), &mut |hit| {
        indexed.insert(top.join(&hit.path), hit.dir);
    })?;
    all.asked += started.elapsed();
    all.compared += walked.items.len();
    all.closed += walked.closed.len();
    for (path, seen) in &walked.items {
        let known = indexed.remove(path);
        if known.is_none_or(|dir| dir != seen.dir) {
            // It may have come or gone between the two readings.
            all.missed += usize::from(there(&place.join(path)) && !knows(index, &place.join(path)));
        }
    }
    for (least, most) in BANDS {
        let mut found = std::collections::HashSet::new();
        ask(index, &folder, deep, &Test::Size(least, most), &mut |hit| {
            found.insert(top.join(hit.path));
        })?;
        for (path, seen) in &walked.items {
            if !seen.dir && (least..=most).contains(&seen.size) && !found.contains(path) {
                // It may have grown between the two readings.
                match missed_by_size(index, &place.join(path)) {
                    Some(size) if rehearsal::forgotten(&place.join(path), size).unwrap_or(false) => all.forgotten += 1,
                    Some(_) => all.ruled_out += 1,
                    None => {}
                }
            }
        }
    }
    // What is left is only in the index.
    for path in indexed.keys() {
        let closed = walked.closed.iter().any(|folder| path.starts_with(folder));
        all.stale += usize::from(!closed && !there(&place.join(path)) && knows(index, &place.join(path)));
    }
    Ok(())
}

/// Whether something is at `path`. A file that this user may not ask about is there too.
fn there(path: &Path) -> bool {
    fs::symlink_metadata(path).map_or_else(|e| e.kind() != io::ErrorKind::NotFound, |_| true)
}

/// The bands of sizes that File Explorer's search offers.
const BANDS: [(u64, u64); 7] = [
    (0, 0),
    (1, 16 << 10),
    ((16 << 10) + 1, 1 << 20),
    ((1 << 20) + 1, 128 << 20),
    ((128 << 20) + 1, 1 << 30),
    ((1 << 30) + 1, 4 << 30),
    ((4 << 30) + 1, u64::MAX),
];

/// The size that the folder tells of a file, if a search for it doesn't find the file now. One that is gone needs no
/// finding.
fn missed_by_size(index: &Index, path: &Path) -> Option<u64> {
    let (folder, name) = (path.parent()?, path.file_name()?);
    let size = fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_name() == name)
        .find_map(|entry| Some(entry.metadata().ok()?.file_size()))?;
    let mut found = false;
    let test = Test::Size(size, size);
    let asked = ask(index, folder, false, &test, &mut |hit| {
        found |= hit.path == Path::new(name)
    });
    (asked.is_err() || !found).then_some(size)
}

/// Whether the index has this very path now.
fn knows(index: &Index, path: &Path) -> bool {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return false;
    };
    let mut known = false;
    let asked = ask(index, folder, false, &Test::anything(), &mut |hit| {
        known |= hit.path == Path::new(name)
    });
    asked.is_ok() && known
}

/// Searches one top folder by name and counts what a walk of it finds otherwise. The walk looks for `text` in plain
/// ASCII, so only names in plain ASCII are compared.
fn filtered(index: &Index, place: &Path, top: Option<&PathBuf>, text: &str, test: &Test) -> io::Result<usize> {
    let Some(top) = top else { return Ok(0) };
    let folder = place.join(top);
    if fs::read_dir(&folder).is_err() {
        return Ok(0);
    }
    let matches = |path: &Path| {
        let name = path.file_name().and_then(OsStr::to_str).filter(|name| name.is_ascii());
        name.is_some_and(|name| {
            let name = name.to_ascii_lowercase();
            if text.starts_with('.') {
                name.ends_with(text)
            } else {
                name.contains(text)
            }
        })
    };
    let mut found = Vec::new();
    ask(index, &folder, true, test, &mut |hit| found.push(top.join(hit.path)))?;
    let found: std::collections::HashSet<PathBuf> = found.into_iter().filter(|path| matches(path)).collect();
    let walked = walk(place, top, true);
    let missed = walked
        .items
        .keys()
        .filter(|path| matches(path) && !found.contains(*path));
    let missed = missed.filter(|path| there(&place.join(path)) && !knows(index, &place.join(path)));
    Ok(missed.count())
}
