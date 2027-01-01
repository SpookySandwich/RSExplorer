//! The named pipe the service answers on. Only SYSTEM, administrators and the users it was installed for may open
//! it, and none of those users may create an instance, so no other process can impersonate the service.

use crate::engine::Engine;
use crate::names;
use crate::proto::{self, Message, Request};
use crate::win::{self, Handle, SecurityDescriptor, os_error, wide};
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED,
    INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects};
use windows::core::PCWSTR;

/// Read and write (`FILE_GENERIC_READ | FILE_GENERIC_WRITE`) without `FILE_CREATE_PIPE_INSTANCE` (0x4).
const USER_ACCESS: u32 = (0x0012_0089 | 0x0012_0116) & !0x4;

/// The pipe's DACL: full control for SYSTEM and administrators, read and write for each allowed user.
/// Protected (P), so nothing is inherited.
pub(crate) fn sddl(allowed: &[String]) -> String {
    let mut sddl = String::from("D:P(A;;GA;;;SY)(A;;GA;;;BA)");
    for sid in allowed.iter().filter(|s| win::is_sid(s)) {
        let _ = write!(sddl, "(A;;0x{USER_ACCESS:x};;;{sid})");
    }
    sddl
}

fn is_pipe_eof(e: &windows::core::Error) -> bool {
    e.code() == ERROR_BROKEN_PIPE.to_hresult() || e.code() == ERROR_PIPE_NOT_CONNECTED.to_hresult()
}

/// Whether a write failed because the client closed its end.
fn client_closed(e: &io::Error) -> bool {
    [ERROR_NO_DATA, ERROR_BROKEN_PIPE]
        .iter()
        .any(|code| e.raw_os_error() == Some(code.0.cast_signed()))
}

/// `limit` in milliseconds as a wait takes it, never as long as `INFINITE` (`u32::MAX`).
fn wait_ms(limit: Duration) -> u32 {
    u32::try_from(limit.as_millis()).map_or(u32::MAX - 1, |ms| ms.min(u32::MAX - 1))
}

/// The listening pipe; stop it to close it.
pub(crate) struct Server {
    stopping: Arc<AtomicBool>,
    stop_event: Arc<Handle>,
    thread: Option<JoinHandle<()>>,
}

/// A manual-reset event that starts unsignaled.
///
/// # Errors
///
/// When Windows can't create the event.
fn manual_event() -> io::Result<Handle> {
    // SAFETY: the call takes no pointer of ours: an unnamed event with default security.
    let h = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map_err(os_error)?;
    // SAFETY: `CreateEventW` just returned this handle, which nothing else owns or closes.
    Ok(unsafe { Handle::from_raw(h) })
}

/// One instance of the pipe `name` with the descriptor `sd`, for asynchronous I/O; the first of them if `first`.
///
/// # Errors
///
/// When Windows can't create the pipe instance, as when `first` is set and something else serves `name` already.
fn instance(name: &str, sd: &SecurityDescriptor, first: bool) -> io::Result<Handle> {
    let attributes = sd.attributes();
    // The first instance must be ours: if anything else already serves the name, fail.
    let mut mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if first {
        mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    // SAFETY: the name ends in a NUL, and the temporary that holds it lives until the call has returned; `attributes`
    // is a local that outlives it too, and points to `sd`'s descriptor, which the borrow keeps alive.
    let handle = unsafe {
        CreateNamedPipeW(
            PCWSTR(wide(name).as_ptr()),
            mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            1 << 19,
            1 << 19,
            0,
            Some(&raw const attributes),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `CreateNamedPipeW` just returned this handle, which nothing else owns or closes.
    Ok(unsafe { Handle::from_raw(handle) })
}

/// Reads and writes an overlapped server pipe handle with bounded timeouts, waking at once on `stop`.
/// It never polls in a sleep loop and never leaves a pending IRP that refers to stack memory.
struct OverlappedPipe<'a> {
    pipe: &'a Handle,
    event: &'a Handle,
    stop: &'a Handle,
    /// When the request being read must be in: no read waits past it, and none starts after it. A client sending a
    /// byte at a time gets no longer than one sending it all at once.
    read_deadline: Instant,
    /// How long each write may wait for a client that stopped reading. A whole answer has no limit, because
    /// one can stream for minutes to an app that checks each match as it reads.
    write_timeout: Duration,
}

/// What a read that runs past `OverlappedPipe::read_deadline` fails with.
fn request_timed_out() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "timed out waiting for request")
}

impl Read for OverlappedPipe<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let left = self
            .read_deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(request_timed_out)?;
        let len = buf.len().min(u32::MAX as usize);
        let mut ov = OVERLAPPED {
            hEvent: self.event.raw(),
            ..Default::default()
        };
        // SAFETY: the event is this value's own, open as long as it is.
        let _ = unsafe { ResetEvent(self.event.raw()) };
        let mut transferred = 0u32;
        // SAFETY: `ov` and `buf` outlive the read: when it is left pending, every path below waits for it to finish (or
        // cancels it and then waits) before either goes.
        match unsafe { ReadFile(self.pipe.raw(), Some(&mut buf[..len]), None, Some(&raw mut ov)) } {
            Ok(()) => {
                // SAFETY: `ov` is the structure this read was started with, and with `true` the call returns only once
                // the read is over; `transferred` is a local.
                match unsafe { GetOverlappedResult(self.pipe.raw(), &raw const ov, &raw mut transferred, true) } {
                    Ok(()) => Ok(transferred as usize),
                    Err(e) if is_pipe_eof(&e) => Ok(0),
                    Err(e) => Err(os_error(e)),
                }
            }
            Err(e) if is_pipe_eof(&e) => Ok(0),
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                let handles = [self.event.raw(), self.stop.raw()];
                let timeout_ms = wait_ms(left);
                // SAFETY: both handles are open events, passed as a slice.
                let wait = unsafe { WaitForMultipleObjects(&handles, false, timeout_ms) };
                if wait == WAIT_OBJECT_0 {
                    // SAFETY: `ov` is the structure this read was started with, and with `true` the call returns only
                    // once the read is over; `transferred` is a local.
                    match unsafe { GetOverlappedResult(self.pipe.raw(), &raw const ov, &raw mut transferred, true) } {
                        Ok(()) => Ok(transferred as usize),
                        Err(e) if is_pipe_eof(&e) => Ok(0),
                        Err(e) => Err(os_error(e)),
                    }
                } else {
                    // Cancel pending IRP and wait for completion before `ov` and `buf` leave scope.
                    // SAFETY: the read is cancelled by its own `ov`, and with `true` `GetOverlappedResult` returns only
                    // once it is over (done or cancelled): after this nothing can write to `buf` or `ov`.
                    let res = unsafe {
                        let _ = CancelIoEx(self.pipe.raw(), Some(&raw const ov));
                        GetOverlappedResult(self.pipe.raw(), &raw const ov, &raw mut transferred, true)
                    };
                    if wait.0 == WAIT_OBJECT_0.0 + 1 {
                        return Ok(0);
                    }
                    if wait == WAIT_TIMEOUT && res.is_ok() && transferred > 0 {
                        return Ok(transferred as usize);
                    }
                    Err(request_timed_out())
                }
            }
            Err(e) => Err(os_error(e)),
        }
    }
}

impl Write for OverlappedPipe<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let len = buf.len().min(1 << 30);
        let mut ov = OVERLAPPED {
            hEvent: self.event.raw(),
            ..Default::default()
        };
        // SAFETY: the event is this value's own, open as long as it is.
        let _ = unsafe { ResetEvent(self.event.raw()) };
        let mut transferred = 0u32;
        // SAFETY: `ov` and `buf` outlive the write: when it is left pending, every path below waits for it to finish
        // (or cancels it and then waits) before either goes.
        match unsafe { WriteFile(self.pipe.raw(), Some(&buf[..len]), None, Some(&raw mut ov)) } {
            Ok(()) => {
                // SAFETY: `ov` is the structure this write was started with, and with `true` the call returns only once
                // the write is over; `transferred` is a local.
                unsafe { GetOverlappedResult(self.pipe.raw(), &raw const ov, &raw mut transferred, true) }
                    .map_err(os_error)?;
                Ok(transferred as usize)
            }
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                // The stop too: `Server::stop` waits for the workers, and a client that stopped reading
                // mustn't hold it up for the whole timeout.
                let handles = [self.event.raw(), self.stop.raw()];
                let timeout_ms = wait_ms(self.write_timeout);
                // SAFETY: both handles are open events, passed as a slice.
                let wait = unsafe { WaitForMultipleObjects(&handles, false, timeout_ms) };
                if wait == WAIT_OBJECT_0 {
                    // SAFETY: `ov` is the structure this write was started with, and with `true` the call returns only
                    // once the write is over; `transferred` is a local.
                    unsafe { GetOverlappedResult(self.pipe.raw(), &raw const ov, &raw mut transferred, true) }
                        .map_err(os_error)?;
                    Ok(transferred as usize)
                } else {
                    // SAFETY: the write is cancelled by its own `ov`, and with `true` `GetOverlappedResult` returns
                    // only once it is over (done or cancelled): after this nothing can read `buf` or write `ov`.
                    let res = unsafe {
                        let _ = CancelIoEx(self.pipe.raw(), Some(&raw const ov));
                        GetOverlappedResult(self.pipe.raw(), &raw const ov, &raw mut transferred, true)
                    };
                    if res.is_ok() && transferred > 0 {
                        return Ok(transferred as usize);
                    }
                    Err(io::Error::new(io::ErrorKind::TimedOut, "timed out writing response"))
                }
            }
            Err(e) => Err(os_error(e)),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Serves the engine to the `allowed` users. Without the protected name there is no service: under any other, a
/// program could take the name first.
///
/// # Errors
///
/// When the pipe can't be created, or the thread that listens on it can't start.
pub(crate) fn serve(engine: Arc<Engine>, allowed: &[String]) -> io::Result<Server> {
    serve_on(names::PIPE, engine, &sddl(allowed))
}

/// Connections answered at once. Further connections, for example from a stuck or hostile local program,
/// are told the service is busy instead of getting a worker.
const MAX_CLIENTS: usize = 32;
/// Above this many active connections, close after each reply instead of keeping idle connections open.
const KEEPALIVE_SOFT_LIMIT: usize = MAX_CLIENTS / 2;
/// How long a client has to send the whole of its first request once connected.
const REQUEST_WAIT: Duration = Duration::from_secs(10);
/// How long a pooled keepalive connection waits for the whole of a follow-up request before closing.
const IDLE_KEEPALIVE: Duration = Duration::from_secs(30);

/// Maximum time a write may block on a client that stopped reading.
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// Idle worker threads exit after this long without a new connection.
const WORKER_IDLE_EXIT: Duration = Duration::from_secs(60);

struct PoolState {
    queue: VecDeque<Handle>,
    idle_workers: usize,
    total_workers: usize,
    closed: bool,
}

struct WorkerPool {
    state: Mutex<PoolState>,
    cv: Condvar,
    engine: Arc<Engine>,
    stopping: Arc<AtomicBool>,
    stop_event: Arc<Handle>,
    active: Arc<AtomicUsize>,
}

impl WorkerPool {
    fn new(
        engine: Arc<Engine>,
        stopping: Arc<AtomicBool>,
        stop_event: Arc<Handle>,
        active: Arc<AtomicUsize>,
    ) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(PoolState {
                queue: VecDeque::new(),
                idle_workers: 0,
                total_workers: 0,
                closed: false,
            }),
            cv: Condvar::new(),
            engine,
            stopping,
            stop_event,
            active,
        })
    }

    fn dispatch(self: &Arc<Self>, pipe: Handle) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.closed {
            self.active.fetch_sub(1, Ordering::SeqCst);
            return;
        }
        state.queue.push_back(pipe);
        // Each waiting worker takes one connection, so another is needed once more wait than workers do.
        // (`idle_workers == 0` misses a worker that was woken but hasn't run yet: a second connection
        // then queues behind the first one's keep-alive, up to IDLE_KEEPALIVE.)
        let spawn = state.queue.len() > state.idle_workers && state.total_workers < MAX_CLIENTS;
        if spawn {
            state.total_workers += 1;
        }
        self.cv.notify_one();
        drop(state);

        if spawn {
            let pool = self.clone();
            if thread::Builder::new()
                .name("pipe-worker".into())
                .spawn(move || pool.worker_loop())
                .is_err()
            {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.total_workers = state.total_workers.saturating_sub(1);
                self.cv.notify_all();
            }
        }
    }

    fn worker_loop(self: Arc<Self>) {
        win::high_qos();
        let Ok(io_event) = manual_event() else {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.total_workers = state.total_workers.saturating_sub(1);
            self.cv.notify_all();
            return;
        };
        loop {
            let pipe = {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                let mut waited = false;
                loop {
                    if let Some(pipe) = state.queue.pop_front() {
                        break Some(pipe);
                    }
                    if state.closed || waited {
                        break None;
                    }
                    state.idle_workers += 1;
                    let (next, timeout) = self
                        .cv
                        .wait_timeout(state, WORKER_IDLE_EXIT)
                        .unwrap_or_else(PoisonError::into_inner);
                    state = next;
                    state.idle_workers -= 1;
                    waited = timeout.timed_out();
                }
            };
            let Some(pipe) = pipe else {
                break;
            };
            let answer = || {
                answer_connection(
                    pipe,
                    &io_event,
                    &self.stop_event,
                    &self.stopping,
                    &self.active,
                    &self.engine,
                );
            };
            // A panic only closes its own connection. If it ended this thread, `active` and `total_workers` would
            // stay too high. The service would then run out of connections, and `shutdown` would never return.
            self.engine.log.catch("answering a request", answer);
            self.active.fetch_sub(1, Ordering::SeqCst);
        }
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.total_workers = state.total_workers.saturating_sub(1);
        self.cv.notify_all();
    }

    fn shutdown(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.closed = true;
        // Drain queued connections that have not started yet.
        let dropped = state.queue.len();
        state.queue.clear();
        if dropped > 0 {
            self.active.fetch_sub(dropped, Ordering::SeqCst);
        }
        self.cv.notify_all();
        drop(
            self.cv
                .wait_while(state, |s| s.total_workers > 0)
                .unwrap_or_else(PoisonError::into_inner),
        );
    }
}

/// Serves `name` with the given DACL. Each connection gets an overlapped pipe instance, which takes
/// `FILE_CREATE_PIPE_INSTANCE`: SYSTEM and administrators have it, users never do.
///
/// # Errors
///
/// When the DACL isn't valid, the first pipe instance can't be created (as when something else serves `name`), an
/// event can't be created, or the listening thread can't start.
pub(crate) fn serve_on(name: &str, engine: Arc<Engine>, sddl: &str) -> io::Result<Server> {
    let sd = SecurityDescriptor::from_sddl(sddl)?;
    let next = instance(name, &sd, true)?;
    let stop_event = Arc::new(manual_event()?);
    let connect_event = manual_event()?;
    let stopping = Arc::new(AtomicBool::new(false));
    let active = Arc::new(AtomicUsize::new(0));
    let pool = WorkerPool::new(engine, stopping.clone(), stop_event.clone(), active.clone());
    let listener = Listener {
        name: name.to_string(),
        sd,
        next,
        connect_event,
        stop_event: stop_event.clone(),
        stopping: stopping.clone(),
        active,
        pool,
    };
    let thread = thread::Builder::new()
        .name("pipe-listener".into())
        .spawn(move || listener.run())?;
    Ok(Server {
        stopping,
        stop_event,
        thread: Some(thread),
    })
}

/// The outcome of waiting for a client on the next pipe instance.
enum Connected {
    Client,
    /// The connect failed. The instance is replaced and nobody is served.
    Failed,
    Stopped,
}

/// State of the listening thread. It waits for a client on the next pipe instance, opens another instance for
/// the client after that, and hands the connected one to the worker pool.
struct Listener {
    name: String,
    sd: SecurityDescriptor,
    next: Handle,
    connect_event: Handle,
    stop_event: Arc<Handle>,
    stopping: Arc<AtomicBool>,
    active: Arc<AtomicUsize>,
    pool: Arc<WorkerPool>,
}

impl Listener {
    fn run(mut self) {
        // The listener and each worker run at high quality of service, as the pool that searches: in a service,
        // Windows would otherwise keep them to the efficient cores, where a connection could wait its turn.
        win::high_qos();
        while !self.stopping.load(Ordering::SeqCst) {
            let client = match self.wait_for_client() {
                Connected::Client => true,
                Connected::Failed => false,
                Connected::Stopped => break,
            };
            if self.stopping.load(Ordering::SeqCst) {
                break;
            }
            let Some(pipe) = self.replace_next() else {
                break;
            };
            if !client {
                continue;
            }
            if self.active.load(Ordering::SeqCst) >= MAX_CLIENTS {
                self.turn_away(&pipe);
                continue;
            }
            self.active.fetch_add(1, Ordering::SeqCst);
            self.pool.dispatch(pipe);
        }
        self.pool.shutdown();
    }

    /// Waits until a client connects to the next instance, or the service stops.
    fn wait_for_client(&self) -> Connected {
        let mut ov = OVERLAPPED {
            hEvent: self.connect_event.raw(),
            ..Default::default()
        };
        // SAFETY: the event is open as long as `connect_event`.
        let _ = unsafe { ResetEvent(self.connect_event.raw()) };
        // SAFETY: `next` is the open pipe instance, and `ov` outlives the connect: when it is left pending, both
        // paths below wait for it to finish (the second cancels it first) before `ov` goes.
        match unsafe { ConnectNamedPipe(self.next.raw(), Some(&raw mut ov)) } {
            Ok(()) => Connected::Client,
            Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => Connected::Client,
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                let handles = [self.connect_event.raw(), self.stop_event.raw()];
                // SAFETY: both handles are open events, passed as a slice.
                let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                if wait == WAIT_OBJECT_0 {
                    let mut transferred = 0u32;
                    // SAFETY: `ov` is the structure this connect was started with, and with `true` the call returns
                    // only once it is over; `transferred` is a local.
                    let finished =
                        unsafe { GetOverlappedResult(self.next.raw(), &raw const ov, &raw mut transferred, true) };
                    if finished.is_ok() {
                        Connected::Client
                    } else {
                        Connected::Failed
                    }
                } else {
                    // SAFETY: the connect is cancelled by its own `ov`, and with `true` `GetOverlappedResult`
                    // returns only once it is over: after this nothing can write to `ov`.
                    unsafe {
                        let _ = CancelIoEx(self.next.raw(), Some(&raw const ov));
                        let mut transferred = 0u32;
                        let _ = GetOverlappedResult(self.next.raw(), &raw const ov, &raw mut transferred, true);
                    }
                    Connected::Stopped
                }
            }
            Err(_) => Connected::Failed,
        }
    }

    /// Opens the instance for the next client and returns the one that was waiting. Retries every second.
    /// `None` if the service stops meanwhile.
    fn replace_next(&mut self) -> Option<Handle> {
        loop {
            match instance(&self.name, &self.sd, false) {
                Ok(fresh) => return Some(std::mem::replace(&mut self.next, fresh)),
                Err(e) => {
                    self.pool
                        .engine
                        .log
                        .line(&format!("can't open another pipe instance: {e}"));
                    if self.stopping.load(Ordering::SeqCst) {
                        return None;
                    }
                    thread::sleep(Duration::from_secs(1));
                }
            }
        }
    }

    /// Tells the client on `pipe` that the service has all the connections it takes, and lets it go.
    fn turn_away(&self, pipe: &Handle) {
        // Small enough for the pipe's buffer, so the write never waits on the client.
        let mut busy_io = OverlappedPipe {
            pipe,
            event: &self.connect_event,
            stop: &self.stop_event,
            read_deadline: Instant::now(),
            write_timeout: Duration::from_secs(2),
        };
        // No FlushFileBuffers: it waits until the client reads, and a client that never does would
        // stop the listener. Closing (never DisconnectNamedPipe) leaves the message to be read.
        let _ = proto::write_message(&mut busy_io, &Message::Elsewhere("the service is busy".into()));
    }
}

impl Server {
    pub(crate) fn stop(mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        // SAFETY: the event is open as long as `self.stop_event`.
        unsafe {
            let _ = SetEvent(self.stop_event.raw());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Whether the client of a connection has gone (closed its end): an app typing fast closes the connection of
/// the search a newer key press replaced, and that search then stops (`Engine::search`). The pipe is asked
/// (`PeekNamedPipe`, which fails once the other end is closed) at most every 2 ms, by whichever of the search's
/// threads asks first; nothing else uses the pipe while the search runs.
struct ClientGone<'a> {
    pipe: &'a Handle,
    began: Instant,
    /// When the pipe was last asked, in µs since `began`.
    asked: AtomicU64,
    gone: AtomicBool,
}

impl<'a> ClientGone<'a> {
    const EVERY_US: u64 = 2_000;

    fn new(pipe: &'a Handle) -> Self {
        ClientGone {
            pipe,
            began: Instant::now(),
            asked: AtomicU64::new(0),
            gone: AtomicBool::new(false),
        }
    }

    fn check(&self) -> bool {
        if self.gone.load(Ordering::Relaxed) {
            return true;
        }
        let now = u64::try_from(self.began.elapsed().as_micros()).unwrap_or(u64::MAX);
        let asked = self.asked.load(Ordering::Relaxed);
        if now.saturating_sub(asked) < Self::EVERY_US
            || self
                .asked
                .compare_exchange(asked, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_err()
        {
            return false;
        }
        // A pipe whose other end is closed makes the call fail, which is what is looked for.
        let gone = win::pipe_available(self.pipe).is_err();
        if gone {
            self.gone.store(true, Ordering::Relaxed);
        }
        gone
    }
}

/// Serves one persistent connection across one or more framed requests until the client closes it,
/// idles out, or the server stops.
fn answer_connection(
    pipe: Handle,
    io_event: &Handle,
    stop_event: &Handle,
    stopping: &AtomicBool,
    active: &AtomicUsize,
    engine: &Arc<Engine>,
) {
    let mut io = OverlappedPipe {
        pipe: &pipe,
        event: io_event,
        stop: stop_event,
        read_deadline: Instant::now(),
        write_timeout: WRITE_TIMEOUT,
    };
    let mut handled = 0usize;
    loop {
        if stopping.load(Ordering::Acquire) {
            break;
        }
        io.read_deadline = Instant::now() + if handled == 0 { REQUEST_WAIT } else { IDLE_KEEPALIVE };
        let Ok(request) = proto::read_request(&mut io) else {
            break;
        };
        let result = match request {
            Request::Status => proto::write_message(&mut io, &Message::Status(engine.status())),
            Request::Search(search) => {
                let gone = ClientGone::new(&pipe);
                engine.search(&search, &mut io, &|| gone.check())
            }
            Request::Switch(on) => {
                let switched = win::client_sid(&pipe).and_then(|user| engine.accounts.switch(&user, on));
                let answer = switched.map_or_else(|e| Message::Elsewhere(e.to_string()), |()| Message::Switched);
                let sent = proto::write_message(&mut io, &answer);
                // Nobody waits for the drives.
                engine.follow_accounts();
                sent
            }
        };
        handled += 1;
        match result {
            Ok(()) => {}
            Err(e) if client_closed(&e) => {
                break;
            }
            Err(e) => {
                engine.log.line(&format!("answering a request failed: {e}"));
                break;
            }
        }
        if stopping.load(Ordering::Acquire) || active.load(Ordering::Relaxed) >= KEEPALIVE_SOFT_LIMIT {
            break;
        }
    }
    // Closing this non-reused server handle signals a clean ERROR_BROKEN_PIPE EOF to the client
    // without discarding buffered bytes. No FlushFileBuffers first: it waits until the client reads, and
    // `Server::stop` waits for this worker.
    drop(pipe);
}

#[cfg(test)]
pub(crate) mod tests;
