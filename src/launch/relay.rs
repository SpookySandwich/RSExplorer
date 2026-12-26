//! Every RSExplorer window starts here. A folder, a selection, a session
//! launch and the default file manager all share one queue. A normal
//! launch still restores tabs. No renderer is needed just to wait.
use super::identity::Identity;
use crate::{listing, places_tree::THIS_PC_PLACE, windows_ui};
use std::{
    ffi::OsString,
    fs::File,
    io::{Read, Write},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{
            ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE,
            HANDLE,
        },
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_SHARE_MODE, FlushFileBuffers,
            OPEN_EXISTING, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
        },
        System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
            GetNamedPipeServerProcessId, PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_TYPE_MESSAGE, PeekNamedPipe, WaitNamedPipeW,
        },
        UI::WindowsAndMessaging::AllowSetForegroundWindow,
    },
    core::HSTRING,
};

const LIMIT: usize = 65536;
const UI_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) enum Startup {
    Forwarded,
    Listen(Listener),
    Separate,
}

/// Whether the process stays without a window, for those that Windows asks for later.
static STAYS: AtomicBool = AtomicBool::new(false);

/// The process ends with its last window, but not before what was started in it is done. A copy
/// goes on without its window, as in Explorer. Called when there is no window left.
pub(crate) fn finish_first(cx: &mut gpui::App) -> bool {
    use crate::shell::running;
    if STAYS.load(Ordering::Relaxed) || !running::any() {
        return false;
    }
    cx.set_quit_mode(gpui::QuitMode::Explicit);
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let over = cx.update(|cx| {
                let reopened = !cx.windows().is_empty();
                if !reopened && running::any() {
                    return false;
                }
                if !STAYS.load(Ordering::Relaxed) {
                    cx.set_quit_mode(gpui::QuitMode::LastWindowClosed);
                    if !reopened {
                        cx.quit();
                    }
                }
                true
            });
            if over {
                break;
            }
        }
    })
    .detach();
    true
}

pub(crate) struct Listener(async_channel::Receiver<Option<Pending>>);

// The default setting can be enabled from any window in this process.
// A second instance, elevated process or capture cannot publish to it.
static WINDOWS: OnceLock<async_channel::Sender<Option<Pending>>> = OnceLock::new();

#[derive(PartialEq, Debug)]
struct Request {
    folder: Option<PathBuf>,
    selected: Option<PathBuf>,
}

impl Request {
    // A one-byte tag followed by the UTF-16 path. No argument parser, shell
    // command or executable can be invoked from this channel.
    fn encode(folder: Option<&Path>, selected: Option<&Path>) -> Option<Vec<u8>> {
        let Some(folder) = folder else {
            return selected.is_none().then(|| vec![2]);
        };
        let mut bytes = vec![u8::from(selected.is_some())];
        bytes.extend(
            selected
                .unwrap_or(folder)
                .as_os_str()
                .encode_wide()
                .flat_map(u16::to_le_bytes),
        );
        (bytes.len() <= LIMIT).then_some(bytes)
    }

    fn decode(data: &[u8]) -> Option<Self> {
        if data == [2] {
            return Some(Self {
                folder: None,
                selected: None,
            });
        }
        let (&tag, bytes) = data.split_first()?;
        if bytes.is_empty() || bytes.len() % 2 != 0 || data.len() > LIMIT {
            return None;
        }
        let units = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect::<Vec<_>>();
        if units.contains(&0) {
            return None;
        }
        let path = PathBuf::from(OsString::from_wide(&units));
        match tag {
            0 if path.is_absolute()
                || path == Path::new(THIS_PC_PLACE)
                || listing::namespace_name(&path).is_some() =>
            {
                Some(Self {
                    folder: Some(path),
                    selected: None,
                })
            }
            1 if path.is_absolute() => Some(Self {
                folder: Some(path.parent()?.to_owned()),
                selected: Some(path),
            }),
            _ => None,
        }
    }
}

fn handle(pipe: &File) -> HANDLE {
    HANDLE(pipe.as_raw_handle())
}

fn bind(name: &HSTRING) -> Option<File> {
    let raw = unsafe {
        CreateNamedPipeW(
            name,
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            32,
            LIMIT as u32,
            300,
            None,
        )
    };
    if raw.is_invalid() {
        return None;
    }
    Some(unsafe { File::from_raw_handle(raw.0) })
}

// The endpoint exists during application startup, before the first wait.
// A caller can already have connected and even exited during that interval.
fn accept(pipe: HANDLE) -> windows::core::Result<bool> {
    match unsafe { ConnectNamedPipe(pipe, None) } {
        Ok(()) => Ok(true),
        Err(error) if error.code() == ERROR_PIPE_CONNECTED.to_hresult() => Ok(true),
        Err(error) if error.code() == ERROR_NO_DATA.to_hresult() => {
            unsafe { DisconnectNamedPipe(pipe) }?;
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn startup(
    folder: Option<&Path>,
    selected: Option<&Path>,
    activate: bool,
    sign_in: bool,
) -> Startup {
    if !activate || crate::shell::capture::made_up() {
        return Startup::Separate;
    }
    let Some((identity, name)) = Identity::local() else {
        return Startup::Separate;
    };
    if let Some(pipe) = bind(&name) {
        return Listener::listen(identity, pipe).map_or(Startup::Separate, Startup::Listen);
    }
    if sign_in {
        return Startup::Forwarded;
    }
    if let Some(bytes) = Request::encode(folder, selected)
        && forward(&identity, &name, &bytes).is_some()
    {
        return Startup::Forwarded;
    }
    Startup::Separate
}

fn forward(identity: &Identity, name: &HSTRING, bytes: &[u8]) -> Option<()> {
    let open = || unsafe {
        CreateFileW(
            name,
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_MODE::default(),
            None,
            OPEN_EXISTING,
            SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            None,
        )
    };
    let raw = match open() {
        Ok(handle) => handle,
        Err(error)
            if error.code() == ERROR_PIPE_BUSY.to_hresult()
                && unsafe { WaitNamedPipeW(name, 350) }.as_bool() =>
        {
            open().ok()?
        }
        Err(_) => return None,
    };
    let mut pipe = unsafe { File::from_raw_handle(raw.0) };
    let mut pid = 0;
    unsafe { GetNamedPipeServerProcessId(raw, &mut pid) }.ok()?;
    let _peer = identity.peer(pid)?;
    let _ = unsafe { AllowSetForegroundWindow(pid) };
    pipe.write_all(bytes).ok()?;
    // More than the UI timeout to allow a concurrently starting process to
    // finish loading. Never hold up a second launch on a frozen application.
    let deadline = Instant::now() + UI_TIMEOUT + Duration::from_secs(1);
    loop {
        let mut available = 0;
        unsafe { PeekNamedPipe(raw, None, 0, None, Some(&mut available), None) }.ok()?;
        if available != 0 {
            let mut ack = [0u8; 1];
            pipe.read_exact(&mut ack).ok()?;
            return (ack[0] == 1).then_some(());
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(8));
    }
}

pub(crate) struct Pending {
    request: Request,
    reply: Option<(Arc<AtomicBool>, mpsc::SyncSender<bool>)>,
}

impl Pending {
    pub(crate) fn new(folder: Option<PathBuf>, selected: Option<PathBuf>) -> Self {
        Self {
            request: Request { folder, selected },
            reply: None,
        }
    }

    fn claim(&self) -> bool {
        self.reply
            .as_ref()
            .is_none_or(|(live, _)| live.swap(false, Ordering::AcqRel))
    }

    pub(crate) fn prepare(
        &self,
        preferences: Option<&crate::prefs::Preferences>,
    ) -> Option<crate::app::Opening> {
        let place = self.first_place(preferences)?;
        crate::app::Opening::start(&place, preferences)
    }

    /// A program started without a folder shows the tabs it was left with.
    fn restores(&self, preferences: Option<&crate::prefs::Preferences>) -> bool {
        preferences.is_some() && self.request.folder.is_none()
    }

    pub(crate) fn shows_home(&self, preferences: Option<&crate::prefs::Preferences>) -> bool {
        self.first_place(preferences).as_deref() == Some(Path::new(listing::HOME_PLACE))
    }

    fn first_place(&self, preferences: Option<&crate::prefs::Preferences>) -> Option<PathBuf> {
        let restores = self.restores(preferences);
        windows_ui::first_place(self.request.folder.as_deref(), preferences, restores)
    }

    async fn reopen(self, cx: &mut gpui::AsyncApp) {
        let preferences = crate::prefs::load();
        // Without a window there is no graphics device. What the window is to show can be read
        // while the device is created, as when the program starts.
        let empty = cx.update(|cx| {
            let empty = cx.windows().is_empty();
            if empty && let Some(place) = self.first_place(Some(&preferences)) {
                crate::app::prepare_place(&place, preferences.show_hidden, None, cx);
            }
            empty
        });
        if empty && windows_ui::resume(cx).await.is_err() {
            cx.update(|cx| {
                crate::app::Opening::discard_unused(cx);
                if cx.windows().is_empty() {
                    crate::window_cache::clear(cx);
                }
            });
            if let Some((_, reply)) = self.reply {
                let _ = reply.send(false);
            }
            return;
        }
        let _ = cx.update(|cx| self.open(Some(preferences), None, cx));
    }

    pub(crate) fn open(
        self,
        preferences: Option<crate::prefs::Preferences>,
        opening: Option<crate::app::Opening>,
        cx: &mut gpui::App,
    ) -> gpui::Result<()> {
        let restore_session = self.restores(preferences.as_ref());
        let Request { folder, selected } = self.request;
        if let Some(opening) = opening {
            cx.set_global(opening);
        }
        let result = windows_ui::open_workspace(cx, folder, selected, preferences, restore_session);
        if restore_session && let Ok(window) = &result {
            // The program itself was started, not a folder through it.
            let _ = window.update(cx, |workspace, window, _| {
                workspace.offer_search_service(window);
            });
        }
        if let Some((_, reply)) = self.reply {
            let _ = reply.send(result.is_ok());
        }
        result.map(|_| ())
    }
}

pub(crate) fn is_primary() -> bool {
    WINDOWS.get().is_some()
}

pub(crate) fn open_start() {
    if let Some(queue) = WINDOWS.get() {
        let _ = queue.try_send(Some(Pending::new(Some(super::explorer_start()), None)));
    }
}

pub(crate) fn wake() {
    if let Some(queue) = WINDOWS.get() {
        let _ = queue.try_send(None);
    }
}

impl Listener {
    fn listen(identity: Identity, mut file: File) -> Option<Self> {
        let (send, recv) = async_channel::bounded(8);
        let worker = send.clone();
        thread::Builder::new()
            .name("rsexplorer-activation".into())
            .spawn(move || {
                let send = worker;
                let pipe = handle(&file);
                let mut buffer = vec![0u8; LIMIT];
                while !send.is_closed() {
                    match accept(pipe) {
                        Ok(true) => {}
                        Ok(false) => continue,
                        Err(_) => break,
                    }
                    if let Some(success) = Self::receive(&mut file, &identity, &mut buffer, &send)
                        && file.write_all(&[u8::from(success)]).is_ok()
                    {
                        let _ = unsafe { FlushFileBuffers(pipe) };
                    }
                    let _ = unsafe { DisconnectNamedPipe(pipe) };
                }
            })
            .ok()?;
        WINDOWS.set(send).ok()?;
        Some(Self(recv))
    }

    // Sign-in needs no graphics or UI until the first window request.
    // Restoration wakes this wait even if a window never arrives.
    pub(crate) fn wait(&self) -> Option<Pending> {
        while crate::default_manager::active() {
            if let Some(next) = self.0.recv_blocking().ok()?
                && next.claim()
            {
                return Some(next);
            }
        }
        None
    }

    pub(crate) fn run(self, cx: &mut gpui::App) {
        // Keep one dispatcher for the application lifetime. Recreating it
        // on each launch leaves stale WinRT factories and receive tasks.
        Self::update_lifetime(cx);
        cx.spawn(async move |cx| {
            while let Ok(item) = self.0.recv().await {
                let Some(next) = item else {
                    cx.update(Self::update_lifetime);
                    continue;
                };
                if next.claim() {
                    next.reopen(cx).await;
                }
            }
        })
        .detach();
    }

    fn update_lifetime(cx: &mut gpui::App) {
        let stays = crate::default_manager::active();
        STAYS.store(stays, Ordering::Relaxed);
        if stays {
            cx.set_quit_mode(gpui::QuitMode::Explicit);
        } else {
            cx.set_quit_mode(gpui::QuitMode::LastWindowClosed);
            if cx.windows().is_empty() && !finish_first(cx) {
                cx.quit();
            }
        }
    }

    fn receive(
        file: &mut File,
        identity: &Identity,
        buffer: &mut [u8],
        sender: &async_channel::Sender<Option<Pending>>,
    ) -> Option<bool> {
        let mut pid = 0;
        unsafe { GetNamedPipeClientProcessId(handle(file), &mut pid) }.ok()?;
        let _peer = identity.peer(pid)?;
        let n = file.read(buffer).ok()?;
        let request = Request::decode(&buffer[..n])?;
        let (outcome, ack) = mpsc::sync_channel(1);
        let live = Arc::new(AtomicBool::new(true));
        sender
            .try_send(Some(Pending {
                request,
                reply: Some((live.clone(), outcome)),
            }))
            .ok()?;
        Some(match ack.recv_timeout(UI_TIMEOUT) {
            Ok(ok) => ok,
            // Once claimed by the UI thread, it owns the request. If it has
            // not started, cancel it before letting the caller open locally.
            Err(_) => !live.swap(false, Ordering::AcqRel),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Exercise the real message pump on a private desktop. We must be able
    /// to open again from zero windows, including the first request after
    /// the last window closes. The test never registers with Windows.
    #[test]
    #[ignore = "run alone with a disposable RSEXPLORER_TEST_PROFILE and LOCALAPPDATA"]
    fn reopening_the_last_window_accepts_only_one_copy_of_each_request() {
        use windows::{
            Win32::System::StationsAndDesktops::{CreateDesktopW, SetThreadDesktop},
            core::PCWSTR,
        };
        let profile = PathBuf::from(std::env::var_os("RSEXPLORER_TEST_PROFILE").unwrap());
        assert!(profile.is_absolute() && profile.is_dir());
        assert_eq!(
            profile.as_os_str(),
            std::env::var_os("LOCALAPPDATA").unwrap()
        );
        let name = HSTRING::from(format!("RSExplorerOpenTest_{}", std::process::id()));
        unsafe {
            let desktop =
                CreateDesktopW(&name, PCWSTR::null(), None, Default::default(), 0xff, None)
                    .unwrap();
            SetThreadDesktop(desktop).unwrap();
        }
        let (sender, receiver) = async_channel::bounded(4);
        let listener = Listener(receiver);
        let (closed, done) = mpsc::channel();
        crate::run_application(false, move |cx| {
            Pending::new(Some(profile.clone()), None)
                .open(None, None, cx)
                .unwrap();
            listener.run(cx);
            cx.set_quit_mode(gpui::QuitMode::Explicit);
            cx.spawn(async move |cx| {
                // Both before and after the grace period, for Home and a folder.
                for (i, pause) in [105, 96, 780, 790, 110, 730, 730, 120]
                    .into_iter()
                    .enumerate()
                {
                    cx.background_executor()
                        .timer(Duration::from_millis(460))
                        .await;
                    cx.update(|cx| {
                        assert_eq!(cx.windows().len(), 1);
                        for window in cx.windows() {
                            window
                                .update(cx, |_, window, _| window.remove_window())
                                .unwrap();
                        }
                    });
                    cx.background_executor()
                        .timer(Duration::from_millis(pause))
                        .await;
                    cx.update(|cx| {
                        assert!(cx.windows().is_empty());
                        assert!(crate::window_cache::is_empty(cx));
                        assert_eq!(cx.graphical_environment().is_some(), pause < 500);
                    });
                    println!("{} cycle {i} closed", std::process::id());
                    let start = if i % 2 == 0 {
                        PathBuf::from(listing::HOME_PLACE)
                    } else {
                        profile.clone()
                    };
                    let (reply, received) = mpsc::sync_channel(1);
                    sender
                        .try_send(Some(Pending {
                            request: Request {
                                folder: Some(start),
                                selected: None,
                            },
                            reply: Some((Arc::new(AtomicBool::new(true)), reply)),
                        }))
                        .unwrap();
                    cx.background_executor()
                        .timer(Duration::from_millis(410))
                        .await;
                    assert!(received.try_recv().unwrap());
                }
                cx.update(|cx| {
                    assert_eq!(cx.windows().len(), 1);
                    closed.send(()).unwrap();
                    cx.quit();
                });
            })
            .detach();
        })
        .unwrap();
        done.recv_timeout(Duration::from_secs(1)).unwrap();
    }
    #[test]
    fn closing_before_the_first_wait_does_not_break_future_requests() {
        let name = HSTRING::from(format!(r"\\.\pipe\RSExplorer.Test.{}", std::process::id()));
        let mut server = bind(&name).unwrap();
        let open = move || {
            let client = unsafe {
                CreateFileW(
                    &name,
                    GENERIC_READ.0 | GENERIC_WRITE.0,
                    FILE_SHARE_MODE::default(),
                    None,
                    OPEN_EXISTING,
                    SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    None,
                )
            }
            .unwrap();
            unsafe { File::from_raw_handle(client.0) }
        };
        drop(open());
        assert!(!accept(handle(&server)).unwrap());
        // After disconnect, clients become eligible only once another
        // ConnectNamedPipe is pending on the listening thread.
        let real = thread::spawn(move || {
            let name = HSTRING::from(format!(r"\\.\pipe\RSExplorer.Test.{}", std::process::id()));
            assert!(unsafe { WaitNamedPipeW(&name, 4000) }.as_bool());
            let mut client = open();
            client.write_all(b"ready").unwrap();
            client
        });
        assert!(accept(handle(&server)).unwrap());
        let mut buffer = [0; 5];
        server.read_exact(&mut buffer).unwrap();
        assert_eq!(&buffer, b"ready");
        drop(real.join().unwrap());
        unsafe { DisconnectNamedPipe(handle(&server)) }.unwrap();
    }
    fn round_trip(path: &Path, selected: Option<&Path>) {
        let bytes = Request::encode(Some(path), selected).unwrap();
        assert_eq!(
            Request::decode(&bytes),
            Some(Request {
                folder: Some(path.into()),
                selected: selected.map(PathBuf::from)
            })
        );
    }
    #[test]
    fn messages_have_one_unambiguous_target() {
        assert_eq!(Request::encode(None, None), Some(vec![2]));
        assert_eq!(
            Request::decode(&[2]),
            Some(Request {
                folder: None,
                selected: None
            })
        );
        assert!(Request::decode(&[2, 65, 0]).is_none());
        assert!(Request::encode(None, Some(Path::new(r"C:\selected"))).is_none());
        round_trip(Path::new(listing::HOME_PLACE), None);
        round_trip(Path::new(THIS_PC_PLACE), None);
        round_trip(Path::new(r"\\machine\share\Folder name"), None);
        round_trip(
            Path::new(r"C:\目录"),
            Some(Path::new(r"C:\目录\🧩, %temp%.txt")),
        );
        for data in [&[][..], &[0u8], &[0, 1, 0, 0, 0], &[6, 65, 0], &[0, 88]] {
            assert!(Request::decode(data).is_none());
        }
        for text in [
            "--restore-defaults",
            "..",
            r"C:relative",
            "shell:AppsFolder",
        ] {
            let bytes = Request::encode(Some(Path::new(text)), None).unwrap();
            assert!(Request::decode(&bytes).is_none());
        }
    }
}
