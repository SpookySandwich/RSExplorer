//! The program's end of the pipe. It checks that the service is genuine, asks it, and installs or removes it by
//! running its executable elevated behind the approval prompt.

#![forbid(unsafe_code)]

use crate::proto::{self, FRAME_HITS, FRAME_JSON, Hit, Message, Request, SearchRequest, Status};
use crate::wanted::Test;
use crate::{names, win};
use std::borrow::Cow;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_CANCELLED, ERROR_PIPE_BUSY};
use windows::Win32::Storage::FileSystem::{FILE_SHARE_NONE, SECURITY_IDENTIFICATION};

mod folders;
#[cfg(test)]
#[cfg(feature = "service")]
mod tests;

pub use folders::Folders;

const SYSTEM: &str = "S-1-5-18";
const ADMINISTRATORS: &str = "S-1-5-32-544";

/// How long the service may say nothing before it is given up on. It answers within milliseconds, and waits ten
/// seconds at most for its own index to catch up.
const STALL_LIMIT: Duration = Duration::from_secs(30);

/// How soon a drive that is still being read is asked about again.
const ASK_AGAIN: Duration = Duration::from_millis(50);

/// What came of a search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Everything in the folder that may match was handed over. Nothing else in it can match, and nothing handed
    /// over means that nothing does.
    Complete,
    /// Only the folders themselves can say: the drive isn't in the index, the service isn't there, or it can't
    /// answer for certain. What was handed over until then is to be ignored. It says why, for a developer.
    Elsewhere(String),
}

/// Where a search gets the files and folders that may match, so that the program doesn't depend on what that is.
pub trait Source {
    /// Hands `each` whatever in `folder` may be what `test` asks for: in all folders below it when `deep`, else only
    /// what is right inside it. Links are not followed. Waits while the drive is still being read. Ends soon after
    /// `cancel` is set, with an answer that means nothing.
    fn search(&self, folder: &Path, deep: bool, test: &Test, cancel: &AtomicBool, each: &mut dyn FnMut(Hit)) -> Answer;
}

/// The index that the service keeps.
#[derive(Debug, Clone)]
pub struct Index {
    pipe: Cow<'static, str>,
    /// An account that may own the pipe besides the system's own, for a pipe that a test serves.
    owner: Option<String>,
    /// How long the service may say nothing before it is given up on.
    patience: Duration,
}

impl Default for Index {
    fn default() -> Index {
        Index {
            pipe: names::PIPE.into(),
            owner: None,
            patience: STALL_LIMIT,
        }
    }
}

impl Source for Index {
    fn search(&self, folder: &Path, deep: bool, test: &Test, cancel: &AtomicBool, each: &mut dyn FnMut(Hit)) -> Answer {
        self.ask_until_read(folder, deep, test, cancel, each)
            .unwrap_or_else(|e| Answer::Elsewhere(e.to_string()))
    }
}

impl Index {
    /// The index behind the pipe called `name`, which this user serves.
    #[cfg(any(all(test, feature = "service"), feature = "any-pipe"))]
    #[must_use]
    pub fn at(name: &str) -> Index {
        Index {
            pipe: format!(r"\\.\pipe\{name}").into(),
            owner: win::current_user_sid().ok(),
            patience: STALL_LIMIT,
        }
    }

    /// How far the index has come.
    ///
    /// # Errors
    ///
    /// `NotFound` when the service isn't running, `PermissionDenied` when this user may not ask it or when something
    /// else answers in its name, and any other error from the pipe.
    pub fn status(&self) -> io::Result<Status> {
        let mut pipe = self.connect()?;
        proto::write_request(&mut pipe, &Request::Status)?;
        let never = AtomicBool::new(false);
        match answer(&mut self.patient(&mut pipe, &never), &mut |_| {})? {
            (Message::Status(status), _) => Ok(status),
            _ => Err(unexpected()),
        }
    }

    /// Switches the index on or off for this account, for which Windows doesn't ask again. The service keeps no index
    /// while every account has it off.
    ///
    /// # Errors
    ///
    /// As [`Index::status`], and when the service can't keep the choice.
    pub fn switch(&self, on: bool) -> io::Result<()> {
        let mut pipe = self.connect()?;
        proto::write_request(&mut pipe, &Request::Switch(on))?;
        let never = AtomicBool::new(false);
        match answer(&mut self.patient(&mut pipe, &never), &mut |_| {})? {
            (Message::Switched, _) => Ok(()),
            (Message::Elsewhere(why), _) => Err(io::Error::other(why)),
            _ => Err(unexpected()),
        }
    }

    /// Asks about `folder`, and asks again for as long as its drive is being read.
    ///
    /// # Errors
    ///
    /// When the folder can't be opened, the service can't be asked, or its answer makes no sense.
    fn ask_until_read(
        &self,
        folder: &Path,
        deep: bool,
        test: &Test,
        cancel: &AtomicBool,
        each: &mut dyn FnMut(Hit),
    ) -> io::Result<Answer> {
        let Some(folder) = win::place_of(folder)? else {
            return Ok(Answer::Elsewhere("the folder isn't on a local drive".into()));
        };
        let request = Request::Search(SearchRequest {
            folder,
            deep,
            test: if win::language_is_known() {
                test.clone()
            } else {
                test.without_names()
            },
        });
        let mut last = (0, Instant::now());
        loop {
            let mut pipe = self.connect()?;
            proto::write_request(&mut pipe, &request)?;
            match answer(&mut self.patient(&mut pipe, cancel), each)? {
                (Message::Done { count }, sent) if count == sent => return Ok(Answer::Complete),
                (Message::Elsewhere(why), _) => return Ok(Answer::Elsewhere(why)),
                (Message::Reading { done, .. }, 0) => {
                    if done != last.0 {
                        last = (done, Instant::now());
                    } else if last.1.elapsed() > self.patience {
                        return Ok(Answer::Elsewhere("the drive takes too long to read".into()));
                    }
                }
                _ => return Err(unexpected()),
            }
            std::thread::sleep(ASK_AGAIN);
            if cancel.load(Ordering::Relaxed) {
                return Err(cancelled());
            }
        }
    }

    fn patient<'a>(&self, pipe: &'a mut File, cancel: &'a AtomicBool) -> Patient<'a> {
        Patient {
            pipe,
            cancel,
            patience: self.patience,
        }
    }

    /// Opens the service's pipe, refusing any server that can't be trusted. A program running as a user could create
    /// a pipe and make up answers, though not under this name, which only the system can take.
    ///
    /// # Errors
    ///
    /// As [`Index::status`].
    fn connect(&self) -> io::Result<File> {
        let mut tries = 0;
        loop {
            // Identification level only. The service can see who is asking but can't act as them.
            let opened = OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(FILE_SHARE_NONE.0)
                .security_qos_flags(SECURITY_IDENTIFICATION.0)
                .open(&*self.pipe);
            match opened {
                Ok(pipe) => {
                    let owner = win::owner_of(&pipe)?;
                    if owner == SYSTEM || owner == ADMINISTRATORS || Some(&owner) == self.owner.as_ref() {
                        return Ok(pipe);
                    }
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "something else answers in the service's name",
                    ));
                }
                Err(e) if tries < 4 && e.raw_os_error() == Some(ERROR_PIPE_BUSY.0.cast_signed()) => {
                    tries += 1;
                    win::wait_for_pipe(&self.pipe, 500);
                }
                Err(e) => return Err(e),
            }
        }
    }
}

fn unexpected() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "an answer that isn't the service's")
}

/// Not `Interrupted`, which `read_exact` takes as a reason to go on.
fn cancelled() -> io::Error {
    io::Error::from_raw_os_error(ERROR_CANCELLED.0.cast_signed())
}

/// Reads an answer to its last message, handing its hits to `each`. Says how many there were.
///
/// # Errors
///
/// When the pipe breaks, or what it carries isn't an answer.
fn answer(pipe: &mut impl Read, each: &mut dyn FnMut(Hit)) -> io::Result<(Message, u64)> {
    let mut count = 0;
    loop {
        let (kind, payload) = proto::read_frame(pipe)?.ok_or(io::ErrorKind::UnexpectedEof)?;
        match kind {
            FRAME_HITS => {
                for hit in proto::decode_hits(&payload).ok_or_else(unexpected)? {
                    count += 1;
                    each(hit);
                }
            }
            FRAME_JSON => {
                let message =
                    serde_json::from_slice(&payload).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                return Ok((message, count));
            }
            _ => return Err(unexpected()),
        }
    }
}

/// A pipe that is read only once there is something to read, so that a search that is no longer wanted ends at once,
/// and one that the service forgot ends at all.
struct Patient<'a> {
    pipe: &'a mut File,
    cancel: &'a AtomicBool,
    patience: Duration,
}

impl Read for Patient<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        const LONGEST: Duration = Duration::from_millis(2);
        let started = Instant::now();
        let mut pause = Duration::from_micros(50);
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(cancelled());
            }
            // A pipe whose other end is closed says so once all that was in it is read.
            if win::pipe_available(self.pipe).map_or(true, |bytes| bytes > 0) {
                return self.pipe.read(buf);
            }
            if started.elapsed() > self.patience {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(LONGEST);
        }
    }
}

/// How the service stands for an account that it was approved for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    /// Whether the account has the index switched on.
    pub on: bool,
    /// The version of the installed service, empty for the first ones.
    pub version: String,
}

/// How the service stands for this account, even if it is temporarily stopped. `None` when it wasn't approved for it:
/// having administrative access to someone else's index doesn't count.
///
/// # Errors
///
/// When Windows can't read the registration or identify the user.
pub fn registration() -> io::Result<Option<Registration>> {
    let users = win::allowed_users()?;
    if users.is_empty() {
        return Ok(None);
    }
    let user = win::current_user_sid()?;
    let holds = |accounts: &[String]| accounts.iter().any(|sid| sid.eq_ignore_ascii_case(&user));
    if !holds(&users) {
        return Ok(None);
    }
    Ok(Some(Registration {
        on: !holds(&win::switched_off()?),
        version: win::installed_version()?,
    }))
}

/// Whether one version is older than another.
#[must_use]
pub fn older(version: &str, than: &str) -> bool {
    let numbers = |text: &str| -> Vec<u32> { text.split('.').map(|part| part.parse().unwrap_or(0)).collect() };
    numbers(version) < numbers(than)
}

/// Installs the service for the current user, or puts the one there up to date, and starts it. `exe` is the service's
/// executable that comes with the program. Windows asks for approval over the window `owner`.
///
/// # Errors
///
/// `ERROR_CANCELLED` when the prompt is declined, and otherwise the Windows error of the step that failed.
pub fn install(exe: &Path, owner: Option<isize>) -> io::Result<()> {
    let user = win::current_user_sid()?;
    elevated(exe, &format!("install --allow-sid {user}"), owner)
}

/// Removes this account from the index. For the last account, also stops and removes the service and its data.
///
/// # Errors
///
/// As [`install`].
pub fn uninstall(exe: &Path, owner: Option<isize>) -> io::Result<()> {
    let user = win::current_user_sid()?;
    elevated(exe, &format!("uninstall --remove-sid {user}"), owner)
}

/// Runs `exe args` behind the approval prompt.
///
/// # Errors
///
/// As [`install`].
fn elevated(exe: &Path, args: &str, owner: Option<isize>) -> io::Result<()> {
    match win::run_elevated(exe, args, owner)? {
        0 => Ok(()),
        code => Err(io::Error::from_raw_os_error(code.cast_signed())),
    }
}
