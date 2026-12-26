//! What the index makes of real files: whatever happens to them, no size that a folder tells of one rules it out.

use super::*;
use crate::tree::IdMap;
use crate::usn::{self, Change, UsnRecord};
use crate::win::{self, SyncHandle};
use crate::{remove_test_files, rough};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use windows::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES};
use windows::Win32::System::Ioctl::READ_USN_JOURNAL_DATA_V1;

/// The drive's own change journal, as any user may read it.
struct Journal {
    folder: SyncHandle,
    id: u64,
    next: i64,
}

impl Journal {
    /// `None` on a drive without a journal.
    fn open(folder: &std::path::Path) -> Option<Journal> {
        let folder = SyncHandle::open(folder, FILE_READ_ATTRIBUTES.0, FILE_FLAG_BACKUP_SEMANTICS.0).unwrap();
        let data = win::query_usn_journal(&folder).ok()?;
        Some(Journal {
            folder,
            id: data.UsnJournalID,
            next: data.NextUsn,
        })
    }

    /// Everything it says since it was last read.
    fn read(&mut self) -> Vec<UsnRecord> {
        let mut all = Vec::new();
        let mut page = vec![0; 1 << 20];
        loop {
            let ask = READ_USN_JOURNAL_DATA_V1 {
                StartUsn: self.next,
                ReasonMask: u32::MAX,
                UsnJournalID: self.id,
                MinMajorVersion: 2,
                MaxMajorVersion: 3,
                ..Default::default()
            };
            let len = win::read_usn_journal_as_a_user(&self.folder, &ask, &mut page).unwrap();
            let (next, records, lost) = usn::parse_page(&page[..len]).unwrap();
            assert_eq!(lost, 0);
            self.next = next;
            if records.is_empty() {
                return all;
            }
            all.extend(records);
        }
    }
}

/// A file as the test knows it.
struct Known {
    /// Its number in the index of the test. The drive's own would need room for millions.
    number: u32,
    size: u64,
    open: Option<File>,
}

/// A name as its folder lists it.
struct Listed {
    path: PathBuf,
    folder: u32,
    reference: u64,
    size: u64,
}

fn list(folders: &[PathBuf; 2]) -> Vec<Listed> {
    let mut all = Vec::new();
    for (n, folder) in (20..).zip(folders) {
        for entry in win::list(folder).unwrap() {
            all.push(Listed {
                path: folder.join(std::ffi::OsString::from_wide(&entry.name)),
                folder: n,
                reference: entry.reference,
                size: entry.size,
            });
        }
    }
    all
}

/// One thing that programs do to files, to any of them.
fn act(
    next: &mut dyn FnMut(usize) -> usize,
    folders: &[PathBuf; 2],
    known: &mut HashMap<u64, Known>,
    listed: &[Listed],
) {
    // Time goes by, for the journal to tell one moment from another.
    if next(40) == 0 {
        std::thread::sleep(std::time::Duration::from_millis(55));
    }
    let new = folders[next(2)].join(format!("{}.bin", next(1 << 40)));
    let size = [0, 10, 500, 5000, 70_000][next(5)];
    let bytes = vec![7; size];
    let writer = |path: &std::path::Path| {
        let mut options = OpenOptions::new();
        options.write(true).create(true);
        options.open(path).unwrap()
    };
    if next(4) == 0 || listed.is_empty() {
        let mut file = writer(&new);
        file.write_all(&bytes).unwrap();
        // Compilers give a file its second name before they close it.
        if next(6) == 0 {
            fs::hard_link(&new, new.with_extension("too")).unwrap();
        }
        let entry = list(folders).into_iter().find(|entry| entry.path == new).unwrap();
        let number = 100 + num::index_u32(known.len());
        let open = (next(2) == 0).then_some(file);
        let size = size as u64;
        known.insert(entry.reference, Known { number, size, open });
        return;
    }
    let one = &listed[next(listed.len())];
    let file = known.get_mut(&one.reference).unwrap();
    // Names come and go, and there are never many.
    if listed.len() > 24 {
        fs::remove_file(&one.path).unwrap();
        return;
    }
    match next(9) {
        // It is written through this name, and stays open or not.
        0 | 1 => {
            let mut opened = writer(&one.path);
            opened.set_len(0).unwrap();
            opened.write_all(&bytes).unwrap();
            file.size = size as u64;
            if next(2) == 0 {
                file.open = Some(opened);
            }
        }
        // Whoever has it open writes on.
        2 | 3 => {
            if let Some(open) = &mut file.open {
                open.set_len(size as u64).unwrap();
                file.size = size as u64;
            }
        }
        4 => file.open = None,
        5 | 6 => fs::hard_link(&one.path, &new).unwrap(),
        7 => fs::remove_file(&one.path).unwrap(),
        _ if next(2) == 0 => fs::rename(&one.path, &new).unwrap(),
        // Somebody looks at it, which corrects this folder.
        _ => drop(
            OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES.0)
                .open(&one.path)
                .unwrap(),
        ),
    }
}

/// The index, and what it was told since it last caught up.
#[derive(Default)]
struct Following {
    tree: Tree,
    said: IdMap<Change>,
}

impl Following {
    /// Takes in what the journal says, `few` words at a time and each with the file as it is by now, as the service does when
    /// it is behind. `again` is whether it reads the files again.
    fn take_in(
        &mut self,
        words: &[UsnRecord],
        few: usize,
        again: bool,
        known: &HashMap<u64, Known>,
        listed: &[Listed],
    ) {
        for few in words.chunks(few) {
            let numbered: Vec<UsnRecord> = few
                .iter()
                .map(|word| UsnRecord {
                    file: make_ref(known[&word.file].number, 1),
                    parent: 0,
                    ..word.clone()
                })
                .collect();
            let mut touched = IdMap::default();
            let since = (!again).then_some(i64::MAX);
            usn::touch(&mut touched, &mut self.said, &numbered, since);
            for word in few {
                let number = known[&word.file].number;
                if touched.remove(&number) == Some(true) {
                    self.read(word.file, self.said[&number], known, listed);
                } else {
                    self.tree.note(number, self.said[&number]);
                }
            }
        }
        self.said.retain(|_, change| change.begun.is_some());
    }

    fn read(&mut self, reference: u64, change: Change, known: &HashMap<u64, Known>, listed: &[Listed]) {
        let names = listed.iter().filter(|entry| entry.reference == reference);
        let state = RecordState {
            seq: 1,
            size: known[&reference].size,
            names: names
                .map(|entry| {
                    let name = entry.path.file_name().unwrap().to_str().unwrap();
                    (parent_ref(entry.folder), name.into())
                })
                .collect(),
            change,
            ..RecordState::default()
        };
        self.tree.set_record(known[&reference].number, &state);
    }

    /// How many names it doubts, and how many of these tell the right size.
    fn check(&self, known: &HashMap<u64, Known>, listed: &[Listed], when: &str) -> (usize, usize) {
        let (mut doubted, mut right) = (0, 0);
        for entry in listed {
            let file = &known[&entry.reference];
            let rec = self.tree.recs[file.number as usize];
            assert!(
                rec.unsure() || rec.size == rough::size(entry.size),
                "{when}: its folder says {}, it has {}, and the index is sure of another",
                entry.size,
                file.size
            );
            doubted += usize::from(rec.unsure());
            right += usize::from(rec.unsure() && rough::size(entry.size) == rough::size(file.size));
        }
        (doubted, right)
    }
}

#[test]
fn no_size_that_a_folder_tells_rules_a_real_file_out() {
    let root = std::env::temp_dir().join(format!("rsexplorer-index-real-{}", std::process::id()));
    remove_test_files(&root);
    let folders = ["a", "b"].map(|name| root.join(name));
    for folder in &folders {
        fs::create_dir_all(folder).unwrap();
    }
    let Some(mut journal) = Journal::open(&root) else {
        return remove_test_files(&root);
    };
    let mut next = random();
    let mut following = Following::default();
    let mut known = HashMap::new();
    let mut words = Vec::new();
    let (mut looked, mut doubted, mut right) = (0, 0, 0);
    for round in 0..1000 {
        for _ in 0..=next(6) {
            act(&mut next, &folders, &mut known, &list(&folders));
        }
        let listed = list(&folders);
        let new: Vec<UsnRecord> = journal
            .read()
            .into_iter()
            .filter(|word| known.contains_key(&word.file))
            .collect();
        following.take_in(&new, 1 + next(8), true, &known, &listed);
        let found = following.check(&known, &listed, "followed");
        looked += listed.len();
        doubted += found.0;
        right += found.1;
        words.extend(new);
        // The drive is read anew, and then all that the journal still says.
        if round % 25 == 0 {
            let mut fresh = Following::default();
            for &reference in known.keys() {
                fresh.read(reference, Change::default(), &known, &listed);
            }
            fresh.take_in(&words, 1 + next(100), false, &known, &listed);
            fresh.check(&known, &listed, "read anew");
        }
    }
    drop(known);
    remove_test_files(&root);
    println!("{looked} looks at names: {doubted} were doubted, {right} of them without need");
    let old = doubted - right;
    assert!(old > looked / 20, "hardly anything was tried");
    assert!(doubted < looked * 3 / 4, "hardly anything is trusted");
}
