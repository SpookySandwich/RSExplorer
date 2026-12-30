//! The answers to the program's requests: a search, and how far the index has come.

use super::{ERROR_BROKEN_PIPE, Engine, Slot};
use crate::proto::{self, DriveState, FRAME_HEAD, FRAME_HITS, Message, SearchRequest, Status};
use crate::query::Matcher;
use crate::tree::{Paths, Search, Tree};
use std::io::{self, Write};
use std::sync::PoisonError;

/// How many matches are looked for before those found are sent. A search for everything on a large drive has
/// millions, and they are never all in memory at once.
const PART: usize = 1 << 14;

/// How many bytes of matches are made ready before they are sent, about. Paths can be long.
const PART_BYTES: usize = 8 << 20;

/// How long a frame gets, about.
const FRAME_BYTES: usize = 512 << 10;

impl Engine {
    pub(crate) fn status(&self) -> Status {
        let slots = self.slots.read().unwrap_or_else(PoisonError::into_inner).clone();
        let drives = slots
            .iter()
            .map(|slot| {
                let mut status = slot.status().clone();
                if status.state == DriveState::Ready {
                    let stats = slot.tree.read().unwrap_or_else(PoisonError::into_inner).stats();
                    (status.files, status.folders, status.memory) = (stats.files, stats.folders, stats.memory);
                    status.unread = slot.following().unread as u64;
                }
                status
            })
            .collect();
        Status {
            version: crate::VERSION.into(),
            drives,
        }
    }

    /// Answers a search with frames of hits, then `Done`; or with one message that says why it can't.
    ///
    /// Stops as soon as `gone` reports the client has left. A fast typist's window closes the connection of the
    /// search a newer key press replaced, and without this the scan would run to its end and find the pipe closed
    /// only at the first write. Ends with a broken-pipe error, as such a write would.
    ///
    /// # Errors
    ///
    /// When writing to `out` fails, or with a broken-pipe error once `gone` says the client has gone.
    pub(crate) fn search(
        &self,
        request: &SearchRequest,
        out: &mut dyn Write,
        gone: &(dyn Fn() -> bool + Sync),
    ) -> io::Result<()> {
        let answer = match self.send_hits(request, out, gone)? {
            Ok(count) => Message::Done { count },
            Err(why) => why,
        };
        proto::write_message(out, &answer)
    }

    /// Sends every hit and says how many there were, or what to say instead of an answer.
    ///
    /// # Errors
    ///
    /// As [`Engine::search`].
    fn send_hits(
        &self,
        request: &SearchRequest,
        out: &mut dyn Write,
        gone: &(dyn Fn() -> bool + Sync),
    ) -> io::Result<Result<u64, Message>> {
        let elsewhere = |why: &str| Ok(Err(Message::Elsewhere(why.into())));
        let Some(matcher) = Matcher::new(&request.test) else {
            return elsewhere("the search asks for too much");
        };
        let Some(slot) = self.slot(request.folder.drive) else {
            return elsewhere("the drive isn't indexed");
        };
        let run = match slot.current(request.folder.serial, &self.stop, gone) {
            Ok(run) => run,
            Err(why) => return Ok(Err(why)),
        };
        let _request = self.begin_request();
        let mut count = 0;
        let mut from = Some(0);
        while let Some(at) = from {
            // Encoded under the lock, because names are only valid until the next change, then sent without it:
            // a client that reads slowly never keeps the index from following its drive.
            let part = {
                let tree = slot.tree.read().unwrap_or_else(PoisonError::into_inner);
                let Some(part) = part_of(&slot, &tree, run, request, &matcher, at, gone) else {
                    return elsewhere("the folder isn't in the index, or the index was made anew");
                };
                part
            };
            if gone() {
                return Err(io::Error::from_raw_os_error(ERROR_BROKEN_PIPE));
            }
            for mut frame in part.frames {
                proto::write_frame(out, FRAME_HITS, &mut frame)?;
            }
            count += part.count;
            from = part.next;
        }
        if count > PART as u64 {
            // A large answer leaves tens of megabytes behind that nothing uses any more.
            crate::win::give_back();
        }
        Ok(Ok(count))
    }
}

/// Some of a search's hits, ready to be sent.
struct Part {
    frames: Vec<Vec<u8>>,
    count: u64,
    /// The record the search goes on from.
    next: Option<u32>,
}

/// The hits from record `from` on, up to about a [`PART`]. `None` when the index is no longer the one numbered `run`,
/// or doesn't hold the folder.
fn part_of(
    slot: &Slot,
    tree: &Tree,
    run: u64,
    request: &SearchRequest,
    matcher: &Matcher,
    from: u32,
    gone: &(dyn Fn() -> bool + Sync),
) -> Option<Part> {
    if !slot.is_run(run) {
        return None;
    }
    let search = Search {
        matcher,
        scope: tree.folder(request.folder.folder)?,
        deep: request.deep,
    };
    let found = tree.search(&search, from, PART, gone);
    let mut part = Part {
        frames: Vec::new(),
        count: 0,
        next: found.next,
    };
    let mut paths = Paths::new(tree, search.scope);
    let mut frame = vec![0; FRAME_HEAD];
    let mut bytes = 0;
    let mut last = None;
    for named in found.names {
        // A file's names go together, so that the next part starts with another file.
        if bytes >= PART_BYTES && last != Some(named.rec) {
            part.next = Some(named.rec);
            break;
        }
        last = Some(named.rec);
        // The search has just reached each of them from the folder, so each has a path from it.
        let (Some(path), Some(rec)) = (paths.of(named), tree.rec(named.rec)) else {
            continue;
        };
        let before = frame.len();
        proto::encode_hit(&mut frame, path, rec.dir());
        bytes += frame.len() - before;
        part.count += 1;
        if frame.len() >= FRAME_BYTES {
            part.frames.push(std::mem::replace(&mut frame, vec![0; FRAME_HEAD]));
        }
    }
    if frame.len() > FRAME_HEAD {
        part.frames.push(frame);
    }
    Some(part)
}
