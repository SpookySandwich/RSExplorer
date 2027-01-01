//! Jobs that may be superseded by a new selection, layout or set of visible
//! rows. A late completion can never clear or replace its successor.
use super::Command;
use crate::{
    shell::{Request, TransferMode, archive, commands::Action, windows_error},
    watch::Change,
};
use futures_channel::oneshot;
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use windows::Win32::Foundation::ERROR_PROCESS_ABORTED;

/// What a file operation is to those that come after it.
#[derive(Clone, Default)]
pub(crate) struct Task {
    /// Over in a moment, and what is asked for next may build on it: a paste on a copy, any
    /// command on a new name.
    brief: bool,
    /// What will be somewhere else or gone.
    pub(super) sources: Vec<PathBuf>,
}

impl Task {
    pub(crate) fn brief(brief: bool) -> Self {
        Self {
            brief,
            sources: Vec::new(),
        }
    }

    pub(super) fn on(sources: Vec<PathBuf>) -> Self {
        Self {
            brief: false,
            sources,
        }
    }

    pub(super) fn of(request: &Request) -> Self {
        match request {
            Request::Rename { paths, .. } => Self {
                brief: true,
                sources: paths.clone(),
            },
            Request::Delete(paths, _)
            | Request::Transfer {
                paths,
                mode: TransferMode::Move,
                ..
            } => Self::on(paths.clone()),
            Request::NewItem { .. }
            | Request::CopyToClipboard(_)
            | Request::CutToClipboard(_)
            | Request::Archive {
                action: archive::Action::Copy | archive::Action::Cut,
                ..
            } => Self::brief(true),
            Request::Open(_)
            | Request::Archive { .. }
            | Request::PasteInto(_)
            | Request::PasteLinks(_)
            | Request::Transfer { .. } => Self::default(),
        }
    }
}

struct Running {
    id: u64,
    task: Task,
    since: Instant,
}

/// The file operations under way. As in Explorer each has a thread of its own, and everything
/// else can be used meanwhile. Explorer renames and copies to the clipboard before it takes the
/// next key, so commands that come within that moment wait for its end.
#[derive(Default)]
pub(crate) struct Operations {
    next: u64,
    running: Vec<Running>,
    /// A brief one is done, and the list may still have to show what came of it.
    settling: bool,
    waiting: Vec<Waiting>,
}

/// A command that has to wait, and what it was meant for. The list can be used meanwhile, and
/// it must never be done to something else.
pub(super) struct Waiting {
    pub(super) command: Command,
    place: PathBuf,
    chosen: Vec<PathBuf>,
}

impl Waiting {
    pub(super) fn new(command: Command, place: PathBuf, chosen: Vec<PathBuf>) -> Self {
        Self {
            command,
            place,
            chosen,
        }
    }

    /// Whether the folder is still in view, with the same items selected if they matter.
    pub(super) fn fits(&self, place: &Path, chosen: &[PathBuf]) -> bool {
        let anywhere = matches!(
            self.command,
            Command::Paste
                | Command::PasteShortcut
                | Command::NewItem(_)
                | Command::NewFolder
                | Command::NewShortcut
        );
        let sorted = |paths: &[PathBuf]| {
            let mut paths = paths.to_vec();
            paths.sort_unstable();
            paths
        };
        self.place == place && (anywhere || sorted(&self.chosen) == sorted(chosen))
    }
}

impl Operations {
    /// A question of Windows' own can hold an operation up. Nobody still means then what was
    /// asked for before it.
    const PATIENCE: Duration = Duration::from_secs(2);

    pub(crate) fn any(&self) -> bool {
        !self.running.is_empty()
    }

    pub(super) fn start(&mut self, task: Task) -> u64 {
        self.next += 1;
        self.running.push(Running {
            id: self.next,
            task,
            since: Instant::now(),
        });
        self.next
    }

    pub(super) fn finish(&mut self, id: u64) {
        let Some(place) = self.running.iter().position(|running| running.id == id) else {
            return;
        };
        let done = self.running.remove(place);
        self.settling |= done.task.brief;
        if done.task.brief && done.since.elapsed() > Self::PATIENCE {
            self.waiting.clear();
        }
    }

    /// Whether any of these is being moved, renamed or deleted already.
    pub(super) fn touch(&self, paths: &[PathBuf]) -> bool {
        self.running
            .iter()
            .any(|running| running.task.sources.iter().any(|busy| paths.contains(busy)))
    }

    pub(super) fn settling(&self) -> bool {
        self.settling || self.running.iter().any(|running| running.task.brief)
    }

    pub(super) fn holds(&self, command: &Command) -> bool {
        self.settling() && builds_on_files(command)
    }

    pub(super) fn wait(&mut self, waiting: Waiting) {
        self.waiting.push(waiting);
    }

    /// What was selected goes by another name now.
    pub(super) fn renamed(&mut self, changes: &[Change]) {
        for change in changes {
            if let Change::Renamed(old, new) = change {
                let chosen = self.waiting.iter_mut().flat_map(|held| &mut held.chosen);
                for path in chosen.filter(|path| *path == old) {
                    path.clone_from(new);
                }
            }
        }
    }

    /// What has waited long enough, once the list shows everything that was done.
    pub(super) fn settled(&mut self) -> Vec<Waiting> {
        if self.running.iter().any(|running| running.task.brief) {
            return Vec::new();
        }
        self.settling = false;
        std::mem::take(&mut self.waiting)
    }
}

fn builds_on_files(command: &Command) -> bool {
    match command {
        Command::System(action) => !matches!(action, Action::Undo | Action::Redo),
        Command::Copy
        | Command::Cut
        | Command::Paste
        | Command::PasteShortcut
        | Command::Rename
        | Command::Recycle
        | Command::DeletePermanently
        | Command::NewItem(_)
        | Command::NewFolder
        | Command::NewShortcut
        | Command::OpenSelection
        | Command::OpenInTab
        | Command::NewWindowSelection
        | Command::OpenWith
        | Command::Share
        | Command::Properties
        | Command::CopyPath
        | Command::FavoriteSelection
        | Command::Picture(_) => true,
        _ => false,
    }
}

#[derive(Default)]
pub(crate) struct Job(Option<Arc<AtomicBool>>);
impl Job {
    pub(crate) fn idle(&self) -> bool {
        self.0.is_none()
    }
    pub(crate) fn start(&mut self) -> Arc<AtomicBool> {
        self.cancel();
        let cancel = Arc::new(false.into());
        self.0 = Some(Arc::clone(&cancel));
        cancel
    }
    /// Transfer a job that began before this view committed its listing.
    pub(super) fn adopt(&mut self, cancel: Arc<AtomicBool>) {
        self.cancel();
        self.0 = Some(cancel);
    }
    pub(crate) fn finish(&mut self, cancel: &Arc<AtomicBool>) -> bool {
        if self
            .0
            .as_ref()
            .is_none_or(|pending| !Arc::ptr_eq(cancel, pending))
        {
            return false;
        }
        self.0 = None;
        true
    }
    pub(crate) fn cancel(&mut self) {
        if let Some(old) = self.0.take() {
            old.store(true, Ordering::Relaxed);
        }
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub(super) fn start_worker<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> io::Result<oneshot::Receiver<T>> {
    let (send, receive) = oneshot::channel();
    thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            let _ = send.send(work());
        })?;
    Ok(receive)
}

pub(crate) async fn on_worker<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> io::Result<T> {
    start_worker(name, work)?.await.map_err(|_| {
        io::Error::other(windows_error(
            ERROR_PROCESS_ABORTED,
            "A background task stopped unexpectedly",
        ))
    })
}
