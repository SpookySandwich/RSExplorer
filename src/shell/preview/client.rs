//! The window's side of a preview: it starts the process that hosts a handler,
//! puts that process's window into the pane, and passes messages. No call here
//! waits for a handler, except `release`, which a file operation makes from its
//! own thread.
use super::protocol::{Command, Event};
use std::{
    fs::File,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicU32, Ordering},
        mpsc::{Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{
            HANDLE, HANDLE_FLAG_INHERIT, HWND, LPARAM, SetHandleInformation, WAIT_OBJECT_0,
        },
        Security::{
            CreateWellKnownSid, DuplicateTokenEx, PSID, SID_AND_ATTRIBUTES, SecurityImpersonation,
            SetTokenInformation, TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE,
            TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel, TokenPrimary, WinLowLabelSid,
        },
        System::{
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW,
                JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject, TerminateJobObject,
            },
            Pipes::CreatePipe,
            SystemServices::SE_GROUP_INTEGRITY,
            Threading::{
                AttachThreadInput, CREATE_NO_WINDOW, CREATE_SUSPENDED, CreateProcessAsUserW,
                CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
                GetCurrentProcess, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
                OpenProcessToken, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION,
                ResumeThread, STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
            },
        },
        UI::WindowsAndMessaging::{
            EnumChildWindows, GetWindowThreadProcessId, IsHungAppWindow, IsWindow, SW_HIDE,
            SW_SHOWNA, SetParent, ShowWindowAsync,
        },
    },
    core::{BOOL, HSTRING, PCWSTR, PWSTR},
};

/// How long a process may take to put a document away before it is ended. An
/// operation on the file waits for this and no longer.
const PATIENCE: Duration = Duration::from_secs(3);

/// How long a handler may freeze while its file is on show. It may just be busy.
const FROZEN: Duration = Duration::from_secs(30);

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct State {
    /// The process and everything it starts end when this closes.
    job: Option<OwnedHandle>,
    window: isize,
    /// Every document up to this ticket has been put away.
    unloaded: u32,
    /// The newest document its handler has finished opening.
    opened: u32,
    /// The handlers' threads whose keyboard is ours.
    joined: Vec<u32>,
    /// When the handler was first seen not to answer.
    stuck: Option<Instant>,
    /// The process has ended, or was never started.
    gone: bool,
}

struct Control {
    commands: Mutex<Option<Sender<Command>>>,
    state: Mutex<State>,
    changed: Condvar,
}

impl Control {
    fn send(&self, command: Command) {
        if let Some(commands) = &*locked(&self.commands) {
            let _ = commands.send(command);
        }
    }

    fn note(&self, change: impl FnOnce(&mut State)) {
        change(&mut locked(&self.state));
        self.changed.notify_all();
    }

    fn kill(&self) {
        locked(&self.commands).take();
        part(&mut locked(&self.state));
        if let Some(job) = locked(&self.state).job.take() {
            let _ = unsafe { TerminateJobObject(HANDLE(job.as_raw_handle()), 1) };
        }
    }

    /// Whether the document is known to be put away before the deadline.
    fn wait(&self, ticket: u32, deadline: Instant) -> bool {
        let mut state = locked(&self.state);
        while !state.gone && state.unloaded < ticket {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }
}

/// What a process has to say, with the process it came from.
#[derive(Clone, Copy, Debug)]
pub(crate) struct News {
    pub host: u32,
    /// Nothing means that the process has ended.
    pub event: Option<Event>,
}

/// A process hosting handlers for one pane.
pub(crate) struct Host {
    pub id: u32,
    /// Whether it runs at low integrity.
    pub low: bool,
    control: Arc<Control>,
}

impl Host {
    /// Returns at once. The process starts on a thread of its own, and commands
    /// given before it is ready wait for it.
    pub(crate) fn start(low: bool, pane: isize, news: async_channel::Sender<News>) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (send, commands) = channel::<Command>();
        let control = Arc::new(Control {
            commands: Mutex::new(Some(send)),
            state: Default::default(),
            changed: Condvar::new(),
        });
        let shared = control.clone();
        let spawned = thread::Builder::new()
            .name("rsexplorer-preview-host".into())
            .spawn(move || {
                let tell = |event| {
                    let _ = news.try_send(News { host: id, event });
                };
                if let Ok(process) = Process::start(low) {
                    let Process {
                        handle,
                        job,
                        mut input,
                        mut output,
                    } = process;
                    shared.note(|state| state.job = Some(job));
                    // A size or a file given to the window before it is in the
                    // pane would be lost, so commands wait for that.
                    let in_pane = match Event::read(&mut output) {
                        Ok(Event::Window(window)) if adopt(window, pane) => {
                            shared.note(|state| state.window = window);
                            true
                        }
                        _ => false,
                    };
                    if !in_pane {
                        shared.kill();
                    }
                    // Commands stop when the pane lets go of this host. Closing
                    // the pipe then asks the process to finish by itself.
                    let ending = shared.clone();
                    let writer = thread::spawn(move || {
                        for command in commands {
                            if command.write(&mut input).is_err() {
                                break;
                            }
                        }
                        drop(input);
                        let wait = PATIENCE.as_millis() as u32;
                        let raw = HANDLE(handle.as_raw_handle());
                        if unsafe { WaitForSingleObject(raw, wait) } != WAIT_OBJECT_0 {
                            ending.kill();
                        }
                    });
                    while let Ok(event) = Event::read(&mut output) {
                        match event {
                            // It has only one, which is in the pane already.
                            Event::Window(_) => {}
                            Event::Unloaded(ticket) => {
                                shared.note(|state| state.unloaded = state.unloaded.max(ticket));
                                tell(Some(event));
                            }
                            Event::Key { .. } => tell(Some(event)),
                            Event::Shown(ticket)
                            | Event::Blank(ticket)
                            | Event::Failed(ticket, _) => {
                                shared.note(|state| {
                                    state.opened = state.opened.max(ticket);
                                    if low {
                                        join(state);
                                    }
                                });
                                tell(Some(event));
                            }
                        }
                    }
                    shared.kill();
                    let _ = writer.join();
                }
                shared.note(|state| state.gone = true);
                locked(&shared.commands).take();
                tell(None);
            });
        if spawned.is_err() {
            control.note(|state| state.gone = true);
        }
        Self { id, low, control }
    }

    pub(crate) fn send(&self, command: Command) {
        if let Command::Show { ticket, path, .. } = &command {
            let mut open = locked(&OPEN);
            open.retain(|(_, ticket, control)| {
                control.upgrade().is_some_and(|control| {
                    let state = locked(&control.state);
                    !state.gone && state.unloaded < *ticket
                })
            });
            open.push((path.clone(), *ticket, Arc::downgrade(&self.control)));
        }
        self.control.send(command);
    }

    /// Shows or hides the process's window. Never waits for that process.
    pub(crate) fn reveal(&self, visible: bool) {
        let window = locked(&self.control.state).window;
        if window != 0 {
            let command = if visible { SW_SHOWNA } else { SW_HIDE };
            let _ = unsafe { ShowWindowAsync(HWND(window as _), command) };
        }
    }

    /// Ends a process that has stopped answering.
    pub(crate) fn kill(&self) {
        self.control.kill();
    }

    /// Looks after a handler that is on show. A frozen one loses the keyboard
    /// at once, and is ended when it stays that way. Never waits for it.
    pub(crate) fn tend(&self) {
        let mut state = locked(&self.control.state);
        let frozen = descendants(state.window)
            .into_iter()
            .any(|(_, window)| unsafe { IsHungAppWindow(HWND(window as _)) }.as_bool());
        if !frozen {
            state.stuck = None;
            // A handler may make more windows as it goes.
            if self.low {
                join(&mut state);
            }
            return;
        }
        part(&mut state);
        let since = *state.stuck.get_or_insert_with(Instant::now);
        drop(state);
        if since.elapsed() > FROZEN {
            self.kill();
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        locked(&self.control.commands).take();
    }
}

type Open = (PathBuf, u32, Weak<Control>);
/// The files handlers may have open, in every window.
static OPEN: Mutex<Vec<Open>> = Mutex::new(Vec::new());

/// Has handlers let go of these files, and of files in these folders, before
/// they are renamed, moved or deleted. Some handlers are only given a name and
/// keep the file locked. Call it from the thread of the operation.
pub(crate) fn release(paths: &[PathBuf]) {
    let holders: Vec<_> = locked(&OPEN)
        .iter()
        .filter(|(open, ..)| paths.iter().any(|path| holds(path, open)))
        .filter_map(|(open, ticket, control)| Some((open.clone(), *ticket, control.upgrade()?)))
        .collect();
    for (_, ticket, control) in &holders {
        control.send(Command::Unload(*ticket));
    }
    let deadline = Instant::now() + PATIENCE;
    for (open, ticket, control) in holders {
        // Most handlers have read the file and closed it. Some still take a
        // second to put it away, which the operation needn't wait for.
        let read = locked(&control.state).opened >= ticket;
        if !(read && unused(&open)) && !control.wait(ticket, deadline) {
            control.kill();
        }
    }
}

/// Whether nobody has the file open.
fn unused(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .is_ok()
}

fn holds(target: &Path, open: &Path) -> bool {
    crate::listing::paths::within(open, target)
}

/// Puts the process's window into the pane. The pane's process has to do this,
/// as one of low integrity may not touch the window of another.
fn adopt(window: isize, pane: isize) -> bool {
    let (window, pane) = (HWND(window as _), HWND(pane as _));
    unsafe { IsWindow(Some(pane)).as_bool() && SetParent(window, Some(pane)).is_ok() }
}

/// The threads that own windows inside this one, other than its own, each with
/// one of its windows.
fn descendants(window: isize) -> Vec<(u32, isize)> {
    unsafe extern "system" fn add(window: HWND, found: LPARAM) -> BOOL {
        // The vector outlives the call that lists the windows.
        let found = unsafe { &mut *(found.0 as *mut Vec<(u32, isize)>) };
        let thread = unsafe { GetWindowThreadProcessId(window, None) };
        if found.iter().all(|(other, _)| *other != thread) {
            found.push((thread, window.0 as isize));
        }
        true.into()
    }
    if window == 0 {
        return Vec::new();
    }
    let window = HWND(window as _);
    let own = unsafe { GetWindowThreadProcessId(window, None) };
    let mut found = Vec::new();
    unsafe {
        let _ = EnumChildWindows(Some(window), Some(add), LPARAM(&raw mut found as isize));
    }
    found.retain(|(thread, _)| *thread != own);
    found
}

/// Windows shares the keyboard between the threads of a window and those of its
/// children, except with a child of low integrity. Nothing in such a handler
/// could be typed into, or scrolled with the keys, so share it here.
fn join(state: &mut State) {
    let own = unsafe { GetWindowThreadProcessId(HWND(state.window as _), None) };
    for (thread, _) in descendants(state.window) {
        if !state.joined.contains(&thread)
            && unsafe { AttachThreadInput(thread, own, true) }.as_bool()
        {
            state.joined.push(thread);
        }
    }
}

fn part(state: &mut State) {
    let own = unsafe { GetWindowThreadProcessId(HWND(state.window as _), None) };
    for thread in state.joined.drain(..) {
        let _ = unsafe { AttachThreadInput(thread, own, false) };
    }
}

struct Process {
    handle: OwnedHandle,
    job: OwnedHandle,
    input: File,
    output: File,
}

fn owned(handle: HANDLE) -> OwnedHandle {
    // Each call site has just been given this handle and nobody else closes it.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

/// One end for the new process to inherit and one that stays here.
fn pipe(ours_reads: bool) -> windows::core::Result<(OwnedHandle, OwnedHandle)> {
    let (mut read, mut write) = Default::default();
    unsafe { CreatePipe(&mut read, &mut write, None, 0) }?;
    let (ours, theirs) = if ours_reads {
        (owned(read), owned(write))
    } else {
        (owned(write), owned(read))
    };
    let raw = HANDLE(theirs.as_raw_handle());
    unsafe { SetHandleInformation(raw, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }?;
    Ok((ours, theirs))
}

impl Process {
    fn start(low: bool) -> io::Result<Self> {
        let program = std::env::current_exe()?;
        let (input, their_input) = pipe(false).map_err(io::Error::other)?;
        let (output, their_output) = pipe(true).map_err(io::Error::other)?;
        let handles = [&their_input, &their_output].map(|end| HANDLE(end.as_raw_handle()));
        let mut line: Vec<u16> = format!(
            "\"{}\" {} {} {}",
            program.display(),
            super::worker::WORKER,
            handles[0].0 as usize,
            handles[1].0 as usize,
        )
        .encode_utf16()
        .chain([0])
        .collect();
        let program = HSTRING::from(program.as_os_str());
        let token = if low {
            Some(low_token().map_err(io::Error::other)?)
        } else {
            None
        };

        let mut size = 0;
        // This only asks for the size, and says so with an error.
        let _ = unsafe { InitializeProcThreadAttributeList(None, 1, None, &mut size) };
        let mut storage = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(storage.as_mut_ptr().cast());
        let job = job().map_err(io::Error::other)?;
        let mut process = PROCESS_INFORMATION::default();
        unsafe {
            InitializeProcThreadAttributeList(Some(list), 1, None, &mut size)
                .map_err(io::Error::other)?;
            // Nothing else that happens to be inheritable is passed on.
            let created = UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                Some(handles.as_ptr().cast()),
                size_of_val(&handles),
                None,
                None,
            )
            .and_then(|()| {
                let mut startup = STARTUPINFOEXW {
                    lpAttributeList: list,
                    ..Default::default()
                };
                startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
                let flags = CREATE_SUSPENDED | CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT;
                let line = Some(PWSTR(line.as_mut_ptr()));
                let startup = &raw const startup.StartupInfo;
                match &token {
                    Some(token) => CreateProcessAsUserW(
                        Some(HANDLE(token.as_raw_handle())),
                        &program,
                        line,
                        None,
                        None,
                        true,
                        flags,
                        None,
                        PCWSTR::null(),
                        startup,
                        &mut process,
                    ),
                    None => CreateProcessW(
                        &program,
                        line,
                        None,
                        None,
                        true,
                        flags,
                        None,
                        PCWSTR::null(),
                        startup,
                        &mut process,
                    ),
                }
            });
            DeleteProcThreadAttributeList(list);
            created.map_err(io::Error::other)?;
        }
        let (handle, main) = (owned(process.hProcess), owned(process.hThread));
        unsafe {
            // It has not run a single instruction yet, so nothing escapes.
            if let Err(error) = AssignProcessToJobObject(
                HANDLE(job.as_raw_handle()),
                HANDLE(handle.as_raw_handle()),
            ) {
                let _ = windows::Win32::System::Threading::TerminateProcess(
                    HANDLE(handle.as_raw_handle()),
                    1,
                );
                return Err(io::Error::other(error));
            }
            ResumeThread(HANDLE(main.as_raw_handle()));
        }
        Ok(Self {
            handle,
            job,
            input: input.into(),
            output: output.into(),
        })
    }
}

fn job() -> windows::core::Result<OwnedHandle> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    unsafe {
        let job = owned(CreateJobObjectW(None, None)?);
        SetInformationJobObject(
            HANDLE(job.as_raw_handle()),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )?;
        Ok(job)
    }
}

/// This user's own rights, without the right to change anything of theirs.
fn low_token() -> windows::core::Result<OwnedHandle> {
    unsafe {
        let mut token = HANDLE::default();
        let access = TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT;
        OpenProcessToken(GetCurrentProcess(), access, &mut token)?;
        let own = owned(token);
        let mut token = HANDLE::default();
        DuplicateTokenEx(
            HANDLE(own.as_raw_handle()),
            access,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &mut token,
        )?;
        let token = owned(token);
        let mut sid = [0u32; 17];
        let mut length = size_of_val(&sid) as u32;
        let sid = PSID(sid.as_mut_ptr().cast());
        CreateWellKnownSid(WinLowLabelSid, None, Some(sid), &mut length)?;
        let label = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES {
                Sid: sid,
                Attributes: SE_GROUP_INTEGRITY as u32,
            },
        };
        SetTokenInformation(
            HANDLE(token.as_raw_handle()),
            TokenIntegrityLevel,
            (&raw const label).cast(),
            size_of_val(&label) as u32 + length,
        )?;
        Ok(token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_held_by_itself_and_by_its_folder() {
        let open = Path::new(r"C:\a\b\c.docx");
        assert!(holds(Path::new(r"C:\a\b\c.docx"), open));
        assert!(holds(Path::new(r"C:\a\b"), open));
        assert!(!holds(Path::new(r"C:\a\b\d.docx"), open));
        assert!(!holds(Path::new(r"C:\a\bc"), open));
    }

    #[test]
    fn a_file_is_unused_once_everyone_has_closed_it() {
        let path = std::env::temp_dir().join(format!("rsexplorer-unused-{}", std::process::id()));
        std::fs::write(&path, "x").unwrap();
        let open = File::open(&path).unwrap();
        assert!(!unused(&path));
        drop(open);
        assert!(unused(&path));
        std::fs::remove_file(&path).unwrap();
        assert!(!unused(&path));
    }

    #[test]
    fn waiting_ends_with_the_document_the_process_or_the_time() {
        let control = Arc::new(Control {
            commands: Mutex::new(None),
            state: Default::default(),
            changed: Condvar::new(),
        });
        let soon = || Instant::now() + Duration::from_millis(30);
        assert!(!control.wait(2, soon()));
        control.note(|state| state.unloaded = 2);
        assert!(control.wait(2, soon()));
        assert!(!control.wait(3, soon()));
        let other = control.clone();
        let ends = thread::spawn(move || other.note(|state| state.gone = true));
        assert!(control.wait(3, Instant::now() + Duration::from_secs(5)));
        ends.join().unwrap();
    }

    #[test]
    fn low_rights_are_really_low() {
        use windows::Win32::Security::{
            GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation,
        };
        let token = low_token().unwrap();
        let mut buffer = [0u64; 16];
        let mut length = 0;
        let level = unsafe {
            GetTokenInformation(
                HANDLE(token.as_raw_handle()),
                TokenIntegrityLevel,
                Some(buffer.as_mut_ptr().cast()),
                size_of_val(&buffer) as u32,
                &mut length,
            )
            .unwrap();
            let sid = (*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
            let last = u32::from(*GetSidSubAuthorityCount(sid)) - 1;
            *GetSidSubAuthority(sid, last)
        };
        assert_eq!(level, 0x1000);
    }
}
