//! One subscription per view with shared directory watches. A library contributes
//! several directories and its description. A compressed folder contributes
//! only its backing file, even while visiting a nested folder.
use std::cell::UnsafeCell;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::future::{Future, poll_fn};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Poll, Waker};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::{ERROR_IO_PENDING, ERROR_NOTIFY_ENUM_DIR, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Globalization::{CSTR_EQUAL, CompareStringOrdinal},
    Storage::FileSystem::{
        FILE_ACTION, FILE_ACTION_ADDED, FILE_ACTION_REMOVED, FILE_ACTION_RENAMED_NEW_NAME,
        FILE_ACTION_RENAMED_OLD_NAME, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED,
        FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_CREATION,
        FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
        FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        ReadDirectoryChangesW,
    },
    System::{
        IO::{CancelIoEx, CancelSynchronousIo, GetOverlappedResult, OVERLAPPED},
        SystemServices::MAXIMUM_WAIT_OBJECTS,
        Threading::{
            CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects,
            WaitForSingleObject,
        },
    },
};

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Target {
    Directory(PathBuf),
    File(PathBuf),
}

/// What happened to one name in a directory, in the order it happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Added(PathBuf),
    Removed(PathBuf),
    Renamed(PathBuf, PathBuf),
}
/// More than this at once is not worth telling one by one.
const MAX_CHANGES: usize = 20_000;

/// One independent, coalescing subscription per view. Exactly matching
/// sets of targets share the native handles, buffers and worker thread.
pub(crate) struct DirectoryWatch {
    inbox: Arc<Inbox>,
    _monitor: Arc<Monitor>,
}

struct Monitor {
    targets: Vec<Target>,
    signal: Arc<Signal>,
    worker: JoinHandle<()>,
}

impl DirectoryWatch {
    pub(crate) fn start(targets: Vec<Target>) -> io::Result<Self> {
        static ACTIVE: Mutex<Vec<Weak<Monitor>>> = Mutex::new(Vec::new());
        let inbox = Arc::new(Inbox::default());
        let mut active = ACTIVE.lock().unwrap();
        active.retain(|slot| slot.strong_count() != 0);
        for monitor in active.iter().filter_map(Weak::upgrade) {
            if monitor.targets == targets && monitor.signal.subscribe(&inbox) {
                return Ok(Self {
                    inbox,
                    _monitor: monitor,
                });
            }
        }

        // Keep blocking opens (including UNC targets) on the monitoring
        // thread. The registry never holds a watch alive after the last tab.
        let signal = Arc::new(Signal {
            stop: create_event()?,
            listeners: Mutex::new(Some(vec![Arc::downgrade(&inbox)])),
        });
        let worker_signal = signal.clone();
        let paths = targets.clone();
        let worker = thread::Builder::new()
            .name("rsexplorer-directory-watch".into())
            .spawn(move || {
                watch(paths, &worker_signal);
                worker_signal.close();
            })?;
        let monitor = Arc::new(Monitor {
            targets,
            signal,
            worker,
        });
        active.push(Arc::downgrade(&monitor));
        Ok(Self {
            inbox,
            _monitor: monitor,
        })
    }

    /// What has happened since the last time. It can be incomplete: Windows drops the names when
    /// too much happens at once.
    pub(crate) fn take(&self) -> Vec<Change> {
        std::mem::take(&mut self.inbox.0.lock().unwrap().changes)
    }

    /// One waiter per subscriber. The future can outlive the tab, but
    /// never keeps its thread or a directory handle alive.
    pub(crate) fn changed(&self) -> impl Future<Output = bool> + Send + 'static {
        let inbox = self.inbox.clone();
        poll_fn(move |cx| {
            let mut state = inbox.0.lock().unwrap();
            if std::mem::take(&mut state.dirty) {
                Poll::Ready(true)
            } else if state.closed {
                Poll::Ready(false)
            } else {
                state.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        })
    }
}

impl Drop for DirectoryWatch {
    fn drop(&mut self) {
        self.inbox.close(true);
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        // Stop an overlapped read via the event. The worker might still
        // be inside a synchronous open, so cancel that case as well.
        unsafe {
            let _ = SetEvent(handle(&self.signal.stop));
            let _ = CancelSynchronousIo(handle(&self.worker));
        }
    }
}

struct Signal {
    stop: OwnedHandle,
    // None means that a failed or stopped worker cannot take new listeners.
    listeners: Mutex<Option<Vec<Weak<Inbox>>>>,
}

impl Signal {
    fn subscribe(&self, inbox: &Arc<Inbox>) -> bool {
        let mut state = self.listeners.lock().unwrap();
        let Some(listeners) = state.as_mut() else {
            return false;
        };
        listeners.retain(|slot| slot.strong_count() != 0);
        listeners.push(Arc::downgrade(inbox));
        true
    }

    fn invalidate(&self, changes: &[Change]) {
        // Release the list lock before waking any executor.
        let subscribers: Vec<_> = self
            .listeners
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .filter_map(Weak::upgrade)
            .collect();
        for inbox in subscribers {
            inbox.invalidate(changes);
        }
    }

    fn close(&self) {
        let subscribers = self.listeners.lock().unwrap().take().unwrap_or_default();
        for inbox in subscribers.iter().filter_map(Weak::upgrade) {
            inbox.close(false);
        }
    }
}

#[derive(Default)]
struct Inbox(Mutex<SignalState>);

#[derive(Default)]
struct SignalState {
    closed: bool,
    dirty: bool,
    changes: Vec<Change>,
    waker: Option<Waker>,
}

impl Inbox {
    fn invalidate(&self, changes: &[Change]) {
        let waker = {
            let mut state = self.0.lock().unwrap();
            if state.closed {
                return;
            }
            state.dirty = true;
            if state.changes.len() + changes.len() > MAX_CHANGES {
                state.changes.clear();
            } else {
                state.changes.extend_from_slice(changes);
            }
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    fn close(&self, cancelled: bool) {
        let waker = {
            let mut state = self.0.lock().unwrap();
            state.closed = true;
            if cancelled {
                state.dirty = false;
            }
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

#[derive(Clone, Copy)]
struct ChangeBatch {
    first: Instant,
    last: Instant,
}

impl ChangeBatch {
    fn deadline(self) -> Instant {
        // Continuous writes still get a refresh once the batch reaches its limit.
        (self.last + DEBOUNCE).min(self.first + MAX_DEBOUNCE)
    }
}

const DEBOUNCE: Duration = Duration::from_millis(125);
const MAX_DEBOUNCE: Duration = Duration::from_millis(750);
const BUFFER_WORDS: usize = 4096;

fn handle(value: &impl AsRawHandle) -> HANDLE {
    HANDLE(value.as_raw_handle())
}

fn create_event() -> io::Result<OwnedHandle> {
    let event = unsafe { CreateEventW(None, true, false, None) }.map_err(io::Error::other)?;
    Ok(unsafe { OwnedHandle::from_raw_handle(event.0) })
}

fn watch(targets: Vec<Target>, signal: &Signal) {
    let stop = handle(&signal.stop);
    let mut slots = Vec::new();
    // Reserve the first event for cancellation. A Windows library supports
    // up to 50 directories, plus a watch on the library description.
    for target in targets.into_iter().take(MAXIMUM_WAIT_OBJECTS as usize - 1) {
        if unsafe { WaitForSingleObject(stop, 0) } == WAIT_OBJECT_0 {
            return;
        }
        if let Ok(slot) = Slot::open(target) {
            slots.push(slot);
        }
    }
    let mut active: Vec<_> = slots
        .iter_mut()
        .filter_map(|slot| Subscription::start(slot).ok())
        .collect();
    let mut events = Vec::with_capacity(active.len() + 1);
    let mut batch: Option<ChangeBatch> = None;
    let mut changes = Vec::new();
    while !active.is_empty() {
        let now = Instant::now();
        let wait_ms = match batch.map(ChangeBatch::deadline) {
            Some(deadline) if deadline <= now => {
                signal.invalidate(&std::mem::take(&mut changes));
                batch = None;
                INFINITE
            }
            Some(deadline) => (deadline.duration_since(now).as_millis() + 1) as u32,
            None => INFINITE,
        };
        events.clear();
        events.push(stop);
        events.extend(active.iter().map(|s| handle(&s.slot.event)));
        let result = unsafe { WaitForMultipleObjects(&events, false, wait_ms) };
        if result == WAIT_OBJECT_0 {
            return;
        }
        if result == WAIT_TIMEOUT {
            continue;
        }
        let Some(index) = (result.0 as usize)
            .checked_sub(1)
            .filter(|i| *i < active.len())
        else {
            break;
        };
        // Put a rearmed subscription at the back so a busy directory cannot
        // monopolize the first event in the wait set.
        let mut subscription = active.remove(index);
        if let Ok(affected) = subscription.next(&mut changes) {
            active.push(subscription);
            if !affected {
                continue;
            }
        }
        let now = Instant::now();
        batch = Some(ChangeBatch {
            first: batch.map_or(now, |start| start.first),
            last: now,
        });
    }
    if batch.is_some() {
        signal.invalidate(&changes);
    }
}

struct Slot {
    directory: File,
    event: OwnedHandle,
    name: Option<Vec<u16>>,
    /// The directory itself, if everything in it is watched.
    root: Option<PathBuf>,
    // Aligned to DWORD. Keep under the SMB limit of 64 KiB. Neither the
    // buffer nor the OVERLAPPED can move while a subscription borrows it.
    buffer: Box<UnsafeCell<[u32; BUFFER_WORDS]>>,
    overlapped: UnsafeCell<OVERLAPPED>,
}

impl Slot {
    fn open(target: Target) -> io::Result<Self> {
        let (directory, name) = match &target {
            Target::Directory(path) => (path.as_path(), None),
            Target::File(path) => {
                let Some((parent, name)) = path.parent().zip(path.file_name()) else {
                    return Err(io::ErrorKind::InvalidInput.into());
                };
                (parent, Some(name.encode_wide().collect()))
            }
        };
        let root = match &target {
            Target::Directory(path) => Some(path.clone()),
            Target::File(_) => None,
        };
        let directory = OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY.0)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED).0)
            .open(directory)?;
        Ok(Self {
            directory,
            event: create_event()?,
            name,
            root,
            buffer: Box::new(UnsafeCell::new([0; BUFFER_WORDS])),
            overlapped: UnsafeCell::new(OVERLAPPED::default()),
        })
    }
}

struct Subscription<'a> {
    slot: &'a Slot,
    pending: bool,
    /// The first half of a rename, whose second can come with the next notification.
    old: Option<PathBuf>,
}

impl<'a> Subscription<'a> {
    fn start(slot: &'a mut Slot) -> windows::core::Result<Self> {
        let mut subscription = Self {
            slot,
            pending: false,
            old: None,
        };
        subscription.arm()?;
        Ok(subscription)
    }

    fn arm(&mut self) -> windows::core::Result<()> {
        debug_assert!(!self.pending);
        let slot = self.slot;
        let event = handle(&slot.event);
        // Do not subscribe to last access. Reading the directory itself can
        // change it, causing a constant read/notification cycle.
        let filter = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_ATTRIBUTES
            | FILE_NOTIFY_CHANGE_SIZE
            | FILE_NOTIFY_CHANGE_LAST_WRITE
            | FILE_NOTIFY_CHANGE_CREATION;
        unsafe {
            ResetEvent(event)?;
            slot.overlapped.get().write(OVERLAPPED {
                hEvent: event,
                ..Default::default()
            });
            if let Err(error) = ReadDirectoryChangesW(
                handle(&slot.directory),
                slot.buffer.get().cast(),
                size_of::<[u32; BUFFER_WORDS]>() as u32,
                false,
                filter,
                None,
                Some(slot.overlapped.get()),
                None,
            ) && error.code() != ERROR_IO_PENDING.to_hresult()
            {
                return Err(error);
            }
        }
        self.pending = true;
        Ok(())
    }

    fn next(&mut self, changes: &mut Vec<Change>) -> windows::core::Result<bool> {
        let result = self.wait();
        self.pending = false;
        let bytes = result?;
        // Zero bytes means the change journal overflowed. The list must
        // be reread, even for a filtered watch.
        let whole =
            bytes != 0 && bytes <= size_of::<[u32; BUFFER_WORDS]>() && bytes.is_multiple_of(2);
        let data = whole.then(|| unsafe {
            std::slice::from_raw_parts(self.slot.buffer.get().cast::<u16>(), bytes / 2)
        });
        if let Some(root) = &self.slot.root {
            match data {
                Some(data) => read_changes(data, root, &mut self.old, changes),
                None => changes.clear(),
            }
        }
        let changed = self
            .slot
            .name
            .as_deref()
            .is_none_or(|expected| data.is_none_or(|data| contains_name(data, expected)));
        self.arm()?;
        Ok(changed)
    }

    fn wait(&self) -> windows::core::Result<usize> {
        let mut bytes = 0;
        let result = unsafe {
            GetOverlappedResult(
                handle(&self.slot.directory),
                self.slot.overlapped.get(),
                &mut bytes,
                true,
            )
        };
        match result {
            Ok(()) => Ok(bytes as usize),
            Err(e) if e.code() == ERROR_NOTIFY_ENUM_DIR.to_hresult() => Ok(0),
            Err(e) => Err(e),
        }
    }
}

impl Drop for Subscription<'_> {
    fn drop(&mut self) {
        if self.pending {
            let _ = unsafe {
                CancelIoEx(
                    handle(&self.slot.directory),
                    Some(self.slot.overlapped.get()),
                )
            };
            // Cancellation is asynchronous. The worker, never the UI thread,
            // waits for Windows to release the borrowed storage.
            let _ = self.wait();
        }
    }
}

/// Each action and name in a chain of FILE_NOTIFY_INFORMATION, which stores offsets and name
/// lengths in bytes. Do not assume a nul terminator, valid Unicode, or a single rename record.
/// False if a provider returned a malformed chain, or if `visit` had seen enough.
fn each_name(mut data: &[u16], mut visit: impl FnMut(u16, &[u16]) -> bool) -> bool {
    loop {
        let [lo, hi, action, _, size_lo, size_hi, rest @ ..] = data else {
            return false;
        };
        let offset = usize::from(*lo) | (usize::from(*hi) << 16);
        let size = usize::from(*size_lo) | (usize::from(*size_hi) << 16);
        if size == 0 || !size.is_multiple_of(2) {
            return false;
        }
        let Some(name) = rest.get(..size / 2) else {
            return false;
        };
        if !visit(*action, name) {
            return false;
        }
        if offset == 0 {
            return true;
        }
        if !offset.is_multiple_of(4) || offset < 12 + size {
            return false;
        }
        let Some(next) = data.get(offset / 2..) else {
            return false;
        };
        data = next;
    }
}

/// Refresh conservatively after a malformed chain.
fn contains_name(data: &[u16], expected: &[u16]) -> bool {
    !each_name(data, |_, name| {
        let same = unsafe { CompareStringOrdinal(name, expected, true) } == CSTR_EQUAL;
        !same
    })
}

fn read_changes(data: &[u16], root: &Path, old: &mut Option<PathBuf>, changes: &mut Vec<Change>) {
    each_name(data, |action, name| {
        let path = root.join(OsString::from_wide(name));
        match FILE_ACTION(u32::from(action)) {
            FILE_ACTION_ADDED => changes.push(Change::Added(path)),
            FILE_ACTION_REMOVED => changes.push(Change::Removed(path)),
            FILE_ACTION_RENAMED_OLD_NAME => *old = Some(path),
            FILE_ACTION_RENAMED_NEW_NAME => changes.push(match old.take() {
                Some(old) => Change::Renamed(old, path),
                None => Change::Added(path),
            }),
            _ => {}
        }
        true
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, task::Context};
    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().collect()
    }

    #[test]
    fn rename_chains_and_broken_notifications() {
        let mut data = vec![16, 0, 4, 0, 4, 0];
        data.extend(wide("xy"));
        data.extend([0, 0, 5, 0, 8, 0]);
        data.extend(wide("Été1"));
        assert!(contains_name(&data, &wide("XY")));
        assert!(contains_name(&data, &wide("été1")));
        assert!(!contains_name(&data, &wide("été")));
        for cut in 0..data.len() {
            assert!(contains_name(&data[..cut], &wide("different")));
        }
        for bad in [3, 4, 8, 12, 44, u16::MAX] {
            data[0] = bad;
            assert!(contains_name(&data, &wide("other")));
        }
    }

    #[test]
    fn changes_keep_their_order_and_pair_the_halves_of_a_rename() {
        let record = |action: u16, name: &str, last: bool| {
            let name = wide(name);
            let mut size = 12 + name.len() * 2;
            size = size.next_multiple_of(4);
            let mut data = vec![if last { 0 } else { size as u16 }, 0, action, 0];
            data.extend([name.len() as u16 * 2, 0]);
            data.extend(name);
            data.resize(size / 2, 0);
            data
        };
        let root = Path::new(r"C:\folder");
        let (mut old, mut changes) = (None, Vec::new());
        let first = [
            record(1, "new.txt", false),
            record(3, "written.txt", false),
            record(4, "a", true),
        ]
        .concat();
        read_changes(&first, root, &mut old, &mut changes);
        let second = [record(5, "b", false), record(2, "gone", true)].concat();
        read_changes(&second, root, &mut old, &mut changes);
        assert_eq!(
            changes,
            [
                Change::Added(root.join("new.txt")),
                Change::Renamed(root.join("a"), root.join("b")),
                Change::Removed(root.join("gone")),
            ]
        );
    }

    struct Temp(PathBuf);
    impl Temp {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir()
                .join(format!("rsexplorer-watch-{}-{name}", std::process::id()));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn shared_monitor_has_independent_waiters_and_last_subscriber_ownership() {
        let temp = Temp::new("shared");
        let subscribe = || DirectoryWatch::start(vec![Target::Directory(temp.0.clone())]).unwrap();
        let first = subscribe();
        let second = subscribe();
        assert!(Arc::ptr_eq(&first._monitor, &second._monitor));
        let monitor = Arc::downgrade(&second._monitor);
        let other = DirectoryWatch::start(vec![Target::File(temp.0.join("data"))]).unwrap();
        assert!(!Arc::ptr_eq(&first._monitor, &other._monitor));
        let mut cx = Context::from_waker(Waker::noop());
        let mut one = std::pin::pin!(first.changed());
        let mut two = std::pin::pin!(second.changed());
        assert!(one.as_mut().poll(&mut cx).is_pending());
        assert!(two.as_mut().poll(&mut cx).is_pending());
        first._monitor.signal.invalidate(&[]);
        assert_eq!(one.as_mut().poll(&mut cx), Poll::Ready(true));
        let mut cancelled = std::pin::pin!(first.changed());
        assert!(cancelled.as_mut().poll(&mut cx).is_pending());
        drop(first);
        assert_eq!(cancelled.as_mut().poll(&mut cx), Poll::Ready(false));
        assert_eq!(two.as_mut().poll(&mut cx), Poll::Ready(true));
        let mut next = std::pin::pin!(second.changed());
        assert!(next.as_mut().poll(&mut cx).is_pending());
        second._monitor.signal.invalidate(&[]);
        assert_eq!(next.as_mut().poll(&mut cx), Poll::Ready(true));
        drop(second);
        assert!(monitor.upgrade().is_none());
    }

    #[test]
    fn filtered_watch_ignores_siblings_and_detects_replacements() {
        let temp = Temp::new("archive");
        let file = temp.0.join("Sample.ZIP");
        let new = temp.0.join("scratch.tmp");
        fs::write(&new, b"v2").unwrap();
        let mut slot = Slot::open(Target::File(file.clone())).unwrap();
        let mut subscription = Subscription::start(&mut slot).unwrap();
        let mut changed = || {
            assert_eq!(
                unsafe { WaitForSingleObject(handle(&subscription.slot.event), 3000) },
                WAIT_OBJECT_0
            );
            subscription.next(&mut Vec::new()).unwrap()
        };
        fs::create_dir(temp.0.join("unrelated")).unwrap();
        assert!(!changed());
        fs::rename(&new, &file).unwrap();
        // Some providers send the original and new name separately.
        assert!(changed() || changed());
        fs::remove_file(file).unwrap();
        assert!(changed());
    }

    #[test]
    fn both_library_roots_notify_and_cancellation_wakes_subscribers() {
        let temp = Temp::new("library");
        let roots = [temp.0.join("1"), temp.0.join("2")];
        for root in &roots {
            fs::create_dir(root).unwrap();
        }
        let watch = DirectoryWatch::start(vec![
            Target::Directory(temp.0.join("missing")),
            Target::Directory(roots[0].clone()),
            Target::Directory(roots[1].clone()),
        ])
        .unwrap();
        struct Notify(std::sync::mpsc::Sender<()>);
        impl std::task::Wake for Notify {
            fn wake(self: Arc<Self>) {
                let _ = self.0.send(());
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let waker = Waker::from(Arc::new(Notify(tx)));
        let mut context = Context::from_waker(&waker);
        // The worker opens directories asynchronously. Exercise the actual
        // batched wakeup without relying on a fixed startup delay.
        for root in roots {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut change = std::pin::pin!(watch.changed());
            assert!(change.as_mut().poll(&mut context).is_pending());
            loop {
                fs::write(root.join("entry"), b"data").unwrap();
                if rx.recv_timeout(DEBOUNCE * 3).is_ok() {
                    break;
                }
                assert!(Instant::now() < deadline);
            }
            assert_eq!(change.as_mut().poll(&mut context), Poll::Ready(true));
        }
        let mut change = std::pin::pin!(watch.changed());
        assert!(change.as_mut().poll(&mut context).is_pending());
        drop(watch);
        rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(change.as_mut().poll(&mut context), Poll::Ready(false));
    }
}
