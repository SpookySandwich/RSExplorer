//! Why the index doesn't trust the size of every file (`usn::Change`): what Windows tells of a file in its folder, in the
//! file itself and in the change journal, with real files in the temporary folder.
#![cfg(windows)]

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::FSCTL_READ_FILE_USN_DATA;

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let root = std::env::temp_dir().join(format!("rsexplorer-sizes-{tag}-{}", std::process::id()));
        fs::create_dir_all(root.join("a")).unwrap();
        fs::create_dir_all(root.join("b")).unwrap();
        Scratch(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The size that a folder tells of the file in it, which is what Explorer and RSExplorer show.
fn listed(path: &Path) -> u64 {
    let entries = fs::read_dir(path.parent().unwrap()).unwrap();
    let entry = entries.flatten().find(|entry| entry.path() == path).unwrap();
    entry.metadata().unwrap().len()
}

/// Where the journal's last word about a file is. `None` on a drive without a journal.
fn journal(file: &File) -> Option<i64> {
    let mut out = [0u64; 128];
    let mut len = 0;
    // SAFETY: the file is open, and the buffer goes with its length in bytes.
    let asked = unsafe {
        DeviceIoControl(
            HANDLE(file.as_raw_handle()),
            FSCTL_READ_FILE_USN_DATA,
            None,
            0,
            Some(out.as_mut_ptr().cast()),
            size_of_val(&out) as u32,
            Some(&raw mut len),
            None,
        )
    };
    asked.ok()?;
    let bytes: Vec<u8> = out.iter().flat_map(|word| word.to_le_bytes()).collect();
    // `USN_RECORD_V3` has two longer file numbers than V2 before it.
    let at = if bytes[4] == 3 { 40 } else { 24 };
    let usn = i64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
    (usn != 0).then_some(usn)
}

fn looked_at(path: &Path) -> File {
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)
        .unwrap()
}

/// A log that a program keeps open grows, the folder is told of it, and the journal is not.
#[test]
fn the_journal_does_not_say_how_an_open_file_grows() {
    let scratch = Scratch::new("open");
    let path = scratch.0.join(r"a\program.log");
    let mut log = File::create(&path).unwrap();
    log.write_all(&[7; 1000]).unwrap();
    let Some(first) = journal(&log) else {
        return; // The drive has no journal.
    };
    log.write_all(&[7; 100_000]).unwrap();
    // Any other program that looks at the file and closes it brings the folder up to date.
    drop(looked_at(&path));
    assert_eq!(
        (listed(&path), journal(&log)),
        (101_000, Some(first)),
        "the folder knows, the journal doesn't"
    );
    log.write_all(&[7; 5000]).unwrap();
    assert_eq!(
        (listed(&path), log.metadata().unwrap().len()),
        (101_000, 106_000),
        "nor does the folder at once"
    );
    drop(log);
    assert_eq!(listed(&path), 106_000);
    assert!(journal(&looked_at(&path)) > Some(first), "closing it is in the journal");
}

/// A file with names in two folders is written through one of them. The other tells its old size until it is opened there.
#[test]
fn only_the_folder_a_file_was_opened_in_knows_its_new_size() {
    let scratch = Scratch::new("linked");
    let (a, b) = (scratch.0.join(r"a\linked.bin"), scratch.0.join(r"b\linked.bin"));
    fs::write(&a, [7; 10]).unwrap();
    fs::hard_link(&a, &b).unwrap();
    assert_eq!((listed(&a), listed(&b)), (10, 10));
    fs::write(&a, [7; 50_000]).unwrap();
    assert_eq!((listed(&a), listed(&b)), (50_000, 10));
    drop(looked_at(&b));
    assert_eq!((listed(&a), listed(&b)), (50_000, 50_000));
}

/// That name is deleted. The other one is the only one now, nobody has the file open, and its folder still tells the old
/// size.
#[test]
fn a_file_with_one_name_can_have_a_folder_that_never_knew_its_size() {
    let scratch = Scratch::new("left");
    let (a, b) = (scratch.0.join(r"a\left.bin"), scratch.0.join(r"b\left.bin"));
    fs::write(&a, [7; 10]).unwrap();
    fs::hard_link(&a, &b).unwrap();
    fs::write(&a, [7; 50_000]).unwrap();
    fs::remove_file(&a).unwrap();
    assert_eq!(listed(&b), 10);
    fs::write(&b, [7; 777]).unwrap();
    assert_eq!(listed(&b), 777, "written through the name it has");
}

/// A file gets its second name while it is still being written, as compilers do it. The second folder is not told when it
/// is closed.
#[test]
fn a_name_given_to_an_open_file_tells_the_size_it_had_then() {
    let scratch = Scratch::new("early");
    let (a, b) = (scratch.0.join(r"a\early.bin"), scratch.0.join(r"b\early.bin"));
    let mut file = File::create(&a).unwrap();
    file.write_all(&[7; 50_000]).unwrap();
    fs::hard_link(&a, &b).unwrap();
    drop(file);
    assert_eq!(listed(&a), 50_000);
    assert!(listed(&b) < 50_000);
}
