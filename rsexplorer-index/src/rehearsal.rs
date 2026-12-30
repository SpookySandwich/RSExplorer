//! A stand-in for the installed service: an index of one folder, read with the rights of whoever runs it, that answers
//! on a pipe of its own. The client, the pipe, the engine and the index are the real ones. Only what needs an
//! administrator is not: the service itself, the drive's file table and its change journal.

#![forbid(unsafe_code)]

use crate::engine::Engine;
use crate::pipe::{self, Server};
use crate::tree::{ROOT, ROOT_SEQ, RecordState, make_ref, split_ref};
use crate::win::{self, SyncHandle};
use crate::wtf8::Wtf8Buf;
use std::collections::HashMap;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use windows::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;

const DIRECTORY: u32 = 0x10;
const REPARSE_POINT: u32 = 0x400;

/// The stand-in while it runs.
pub struct Rehearsal {
    engine: Arc<Engine>,
    server: Option<Server>,
}

/// Starts to answer for `folder` on the pipe called `pipe`.
///
/// # Errors
///
/// When the folder isn't on a local drive, or the pipe can't be served.
pub fn start(folder: &Path, pipe: &str) -> io::Result<Rehearsal> {
    let place = win::place_of(folder)?.ok_or(io::ErrorKind::Unsupported)?;
    let folder = folder.to_owned();
    let engine = Engine::rehearse(place.drive, place.serial, move || states(&folder, place.folder));
    let access = format!("D:P(A;;GA;;;{})", win::current_user_sid()?);
    let server = pipe::serve_on(&format!(r"\\.\pipe\{pipe}"), engine.clone(), &access)?;
    Ok(Rehearsal {
        engine,
        server: Some(server),
    })
}

impl Rehearsal {
    /// How many searches it was asked for.
    #[must_use]
    pub fn searches(&self) -> u64 {
        self.engine.searches()
    }
}

impl Drop for Rehearsal {
    fn drop(&mut self) {
        if let Some(server) = self.server.take() {
            server.stop();
        }
        self.engine.stop();
    }
}

/// Whether the change journal no longer says what became of the file at `path`, whose folder tells the size `listed`, and
/// the file itself has another. An index that was made since can't know that the folder is wrong (README.md, Limits).
/// Asking corrects the folder.
///
/// # Errors
///
/// When the file can't be opened for its attributes, or its drive has no journal.
pub fn forgotten(path: &Path, listed: u64) -> io::Result<bool> {
    let file = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .open(path)?;
    if file.metadata()?.len() == listed {
        return Ok(false);
    }
    let file = SyncHandle::open(path, FILE_READ_ATTRIBUTES.0, 0)?;
    Ok(win::last_usn(&file)? < win::query_usn_journal(&file)?.FirstUsn)
}

/// The state of `folder`, whose file reference is `reference`, and of everything below it, as the drive's own records
/// would say it. It hangs right in the root, whatever folders it is in.
fn states(folder: &Path, reference: u64) -> Vec<(u32, RecordState)> {
    let mut states: HashMap<u64, RecordState> = HashMap::new();
    let top = RecordState {
        dir: true,
        names: vec![(make_ref(ROOT, ROOT_SEQ), "rehearsal".into())],
        ..RecordState::default()
    };
    states.insert(reference, top);
    let mut folders: Vec<(PathBuf, u64)> = vec![(folder.to_owned(), reference)];
    while let Some((path, parent)) = folders.pop() {
        for entry in win::list(&path).unwrap_or_default() {
            let dir = entry.attributes & DIRECTORY != 0;
            if dir && entry.attributes & REPARSE_POINT == 0 {
                folders.push((path.join(std::ffi::OsString::from_wide(&entry.name)), entry.reference));
            }
            // A file with several names is one record.
            let state = states.entry(entry.reference).or_insert_with(|| RecordState {
                dir,
                modified: entry.modified,
                size: entry.size,
                ..RecordState::default()
            });
            state.names.push((parent, Wtf8Buf::from_wide(&entry.name)));
        }
    }
    states
        .into_iter()
        .filter_map(|(reference, state)| {
            let (number, seq) = split_ref(reference);
            Some((u32::try_from(number).ok()?, RecordState { seq, ..state }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Answer, Index, Source, Test};
    use std::fs;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn the_journal_still_speaks_of_a_file_that_was_just_written() {
        let path = std::env::temp_dir().join(format!("rsexplorer-forgotten-{}", std::process::id()));
        fs::write(&path, "12345").unwrap();
        let same = forgotten(&path, 5);
        let other = forgotten(&path, 4);
        fs::remove_file(&path).unwrap();
        assert!(!same.unwrap());
        // A drive without a journal has no answer.
        assert!(!other.unwrap_or_default());
    }

    /// The whole way from the program to the index and back, over a real pipe and real files: what a search finds is
    /// what is there at that moment.
    #[test]
    fn finds_what_is_in_a_real_folder_the_moment_it_is_there() {
        let dir = std::env::temp_dir().join(format!("rsexplorer-rehearsal-{}", std::process::id()));
        crate::remove_test_files(&dir);
        fs::create_dir_all(dir.join(r"a\b")).unwrap();
        fs::write(dir.join(r"a\b\Café report.txt"), "12345").unwrap();
        fs::write(dir.join("報告.docx"), "").unwrap();
        fs::hard_link(dir.join("報告.docx"), dir.join(r"a\second name.docx")).unwrap();
        let pipe = format!("rsexplorer-index-rehearsal-{}", std::process::id());
        let rehearsal = start(&dir, &pipe).unwrap();
        let index = Index::at(&pipe);
        let never = AtomicBool::new(false);
        let find = |folder: &Path, deep: bool, test: &Test| {
            let mut hits = Vec::new();
            let answer = index.search(folder, deep, test, &never, &mut |hit| hits.push(hit));
            assert_eq!(answer, Answer::Complete);
            hits.sort_by(|a, b| a.path.cmp(&b.path));
            hits
        };
        let paths = |folder: &Path, deep: bool, test: &Test| -> Vec<PathBuf> {
            find(folder, deep, test).into_iter().map(|hit| hit.path).collect()
        };
        let word = |word: &str| Test::Word(word.into());
        assert_eq!(paths(&dir, true, &word("cafe")), [Path::new(r"a\b\Café report.txt")]);
        assert_eq!(paths(&dir, true, &Test::like("*.docx")).len(), 2);
        assert_eq!(
            paths(&dir, false, &Test::anything()),
            [Path::new("a"), Path::new("報告.docx")]
        );
        assert_eq!(paths(&dir.join("A"), true, &Test::Folder), [Path::new("b")]);
        assert_eq!(paths(&dir, true, &word("nothing like it")), Vec::<PathBuf>::new());
        assert!(!find(&dir, true, &word("report"))[0].dir);
        assert_eq!(
            paths(&dir, true, &Test::Size(5, 5)),
            [Path::new(r"a\b\Café report.txt")]
        );

        for round in 0..20 {
            let (made, renamed) = (format!("made {round}.tmp"), format!("renamed {round}.tmp"));
            fs::write(dir.join(&made), "").unwrap();
            assert_eq!(paths(&dir, true, &Test::like("*.tmp")), [Path::new(&made)]);
            fs::rename(dir.join(&made), dir.join("a").join(&renamed)).unwrap();
            assert_eq!(paths(&dir, true, &Test::like("*.tmp")), [Path::new("a").join(&renamed)]);
            fs::remove_file(dir.join("a").join(&renamed)).unwrap();
            assert_eq!(paths(&dir, true, &Test::like("*.tmp")), Vec::<PathBuf>::new());
        }
        // A folder that isn't in the index is not taken for an empty one.
        let outside = index.search(&std::env::temp_dir(), true, &word("x"), &never, &mut |_| {});
        assert!(matches!(outside, Answer::Elsewhere(_)), "{outside:?}");
        drop(rehearsal);
        crate::remove_test_files(&dir);
        assert!(index.status().is_err());
    }
}
