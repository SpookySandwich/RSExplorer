//! New versions of an installed RSExplorer. The setup of the newest release is downloaded, checked against the key
//! below and run once the last window is closed. It closes what still waits in the background, replaces the files and
//! starts that again. A portable copy is its user's to replace.
mod http;
mod release;

use crate::{
    app::work::on_worker,
    prefs,
    shell::{capture, running, search_service},
    tabs::Workspace,
};
use futures_channel::oneshot;
use gpui::{App, AppContext, AsyncApp, Context, Entity, Global, Task, WeakEntity};
use release::{Release, Source};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime},
};
use winreg::{HKCU, HKLM};

/// The public half of the key that the release workflow signs the setup with.
const KEY: &str = "RWTKgHU8JKgXo6U+p0Q+OPqjkEXrGFeiRSGCsGhxaqGbjsgnfHDJ3Unf";
const RELEASES: &str = "https://github.com/SpookySandwich/RSExplorer/releases";
const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\RSExplorer_is1";
const INTERVAL: Duration = Duration::from_hours(24);
/// The start of the program is no time for this.
const SETTLED: Duration = Duration::from_mins(1);

pub(crate) struct Ready {
    release: Release,
    setup: PathBuf,
}

pub(crate) enum State {
    Idle,
    Checking,
    Current,
    Downloading,
    Ready(Box<Ready>),
    Failed(String),
}

pub(crate) struct Updates {
    source: Source,
    everyone: bool,
    automatic: bool,
    state: State,
    watch: Option<Task<()>>,
}

struct Shared(Entity<Updates>);
impl Global for Shared {}

/// The updates of this copy, if the setup has installed it and this process answers for it.
pub(crate) fn shared(cx: &App) -> Option<Entity<Updates>> {
    cx.try_global::<Shared>().map(|shared| shared.0.clone())
}

/// Whether the setup installed this copy for all users, or `None` for one that it didn't install.
fn installed() -> Option<bool> {
    let file = |path: &Path| fs::canonicalize(path).ok();
    let own = file(std::env::current_exe().ok()?.parent()?)?;
    [(HKCU, false), (HKLM, true)]
        .into_iter()
        .find_map(|(root, everyone)| {
            let key = root.open_subkey(UNINSTALL).ok()?;
            let folder: String = key.get_value("InstallLocation").ok()?;
            (file(Path::new(&folder))? == own).then_some(everyone)
        })
}

fn source() -> Option<(Source, bool)> {
    let source = |releases| Source {
        releases,
        key: KEY,
        proxy: false,
    };
    // The comparison build can be given releases of its own.
    #[cfg(feature = "comparison")]
    if let Ok(releases) = std::env::var("RSEXPLORER_COMPARE_RELEASES") {
        return Some((source(releases.leak()), false));
    }
    Some((source(RELEASES), installed()?))
}

/// Called once, by the process that opens every window.
pub(crate) fn start(automatic: bool, proxy: bool, cx: &mut App) {
    let Some((source, everyone)) = source() else {
        return;
    };
    let updates = cx.new(|cx| {
        let mut updates = Updates {
            source: Source { proxy, ..source },
            everyone,
            automatic,
            state: State::Idle,
            watch: None,
        };
        updates.watch(cx);
        updates
    });
    cx.set_global(Shared(updates));
    // The process ends with its last window unless it waits for Win+E.
    cx.on_app_quit(|cx| {
        install_if_idle(cx);
        std::future::ready(())
    })
    .detach();
}

/// The last window is closed. A process that stays is replaced too, once everything in it has come to its end.
pub(crate) fn windows_closed(cx: &mut App) {
    let installs = |updates: Entity<Updates>| updates.read(cx).installs_itself();
    if !crate::default_manager::active() || !shared(cx).is_some_and(installs) {
        return;
    }
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            if cx.update(|cx| !cx.windows().is_empty() || install_if_idle(cx)) {
                break;
            }
        }
    })
    .detach();
}

/// True unless something still runs here.
fn install_if_idle(cx: &mut App) -> bool {
    if !cx.windows().is_empty() || running::any() {
        return false;
    }
    if let Some(updates) = shared(cx)
        && updates.read(cx).installs_itself()
    {
        updates.update(cx, |updates, _| updates.install(&["/IDLE"]));
    }
    true
}

fn last_check() -> Option<PathBuf> {
    Some(crate::cache::directory()?.join("update-check.txt"))
}

fn until_next_check() -> Duration {
    last_check()
        .and_then(|path| fs::metadata(path).ok()?.modified().ok())
        .and_then(|last| SystemTime::now().duration_since(last).ok())
        .map_or(SETTLED, |past| INTERVAL.saturating_sub(past).max(SETTLED))
}

fn downloads() -> io::Result<PathBuf> {
    let profile = crate::cache::profile().ok_or(io::ErrorKind::NotFound)?;
    Ok(profile.join("updates"))
}

fn find(source: Source) -> io::Result<Option<Release>> {
    let version = env!("CARGO_PKG_VERSION");
    if let Some(path) = last_check() {
        fs::create_dir_all(path.parent().unwrap_or(&path))?;
        // A file that stays empty keeps its date.
        fs::write(path, version)?;
    }
    let newer = source.newer(version)?;
    if newer.is_none() {
        // The setup that brought this version has done its work.
        let _ = fs::remove_dir_all(downloads()?);
    }
    Ok(newer)
}

fn download(source: Source, release: Release) -> io::Result<Ready> {
    let setup = source.download(&release, &downloads()?)?;
    Ok(Ready { release, setup })
}

impl Ready {
    fn install(&self, source: Source, more: &[&str]) {
        let run = || {
            capture::allow_operation("Install an update").map_err(io::Error::other)?;
            let _checked = source.open(&self.release, &self.setup)?;
            Command::new(&self.setup)
                .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
                .args(more)
                .spawn()
        };
        if let Err(error) = run() {
            crate::log::line(format_args!("the update was not installed: {error}"));
        }
    }
}

impl Updates {
    pub(crate) fn automatic(&self) -> bool {
        self.automatic
    }

    /// Whether the proxy is used where GitHub can't be reached.
    pub(crate) fn proxy(&self) -> bool {
        self.source.proxy
    }

    pub(crate) fn set_proxy(&mut self, proxy: bool, cx: &mut Context<Self>) {
        self.source.proxy = proxy;
        prefs::save_update_proxy(proxy);
        cx.refresh_windows();
    }

    pub(crate) fn state(&self) -> &State {
        &self.state
    }

    /// Whether a setup is ready that runs once RSExplorer is idle. It waits for the user's click if that is how updates
    /// are wanted, or if it will need an administrator: for all users, or for a newer search service.
    pub(crate) fn installs_itself(&self) -> bool {
        matches!(&self.state, State::Ready(ready) if self.automatic
            && !self.everyone
            && !search_service::older_than(&ready.release.service))
    }

    pub(crate) fn set_automatic(&mut self, automatic: bool, cx: &mut Context<Self>) {
        self.automatic = automatic;
        prefs::save_automatic_updates(automatic);
        self.watch(cx);
        cx.refresh_windows();
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        self.watch = self.automatic.then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(until_next_check()).await;
                    let Ok(over) = this.update(cx, |updates, cx| updates.run(false, cx)) else {
                        break;
                    };
                    let _ = over.await;
                }
            })
        });
    }

    pub(crate) fn check(&mut self, cx: &mut Context<Self>) {
        drop(self.run(true, cx));
    }

    /// Looks for an update and downloads it. Once begun it goes on to its end, whatever becomes of the switch.
    fn run(&mut self, asked: bool, cx: &mut Context<Self>) -> oneshot::Receiver<()> {
        let (done, over) = oneshot::channel();
        cx.spawn(async move |this, cx| {
            if let Err(error) = Self::update(&this, cx).await {
                crate::log::line(format_args!("no update: {error}"));
                // What nobody asked for is tried again tomorrow.
                let state = if asked {
                    State::Failed(crate::shell::io_message(&error))
                } else {
                    State::Idle
                };
                Self::show(&this, state, cx);
            }
            let _ = done.send(());
        })
        .detach();
        over
    }
    fn show(this: &WeakEntity<Self>, state: State, cx: &mut AsyncApp) {
        let _ = this.update(cx, |updates, cx| {
            updates.state = state;
            cx.refresh_windows();
        });
    }

    async fn update(this: &WeakEntity<Self>, cx: &mut AsyncApp) -> io::Result<()> {
        let source = this.read_with(cx, |updates, _| match updates.state {
            State::Checking | State::Downloading | State::Ready(_) => None,
            _ => Some(updates.source),
        });
        let Ok(Some(source)) = source else {
            return Ok(());
        };
        Self::show(this, State::Checking, cx);
        let Some(release) = on_worker("rsexplorer-update", move || find(source)).await?? else {
            Self::show(this, State::Current, cx);
            return Ok(());
        };
        Self::show(this, State::Downloading, cx);
        let ready = on_worker("rsexplorer-update", move || download(source, release)).await??;
        Self::show(this, State::Ready(Box::new(ready)), cx);
        cx.update(|cx| {
            if cx.windows().is_empty() {
                windows_closed(cx);
            }
        });
        Ok(())
    }

    /// Closing several windows would lose the tabs of all but one, and what still runs must come to its end.
    pub(crate) fn can_restart(cx: &App) -> bool {
        cx.windows().len() == 1 && !running::any()
    }

    /// The setup closes the window, and opens it again as it was.
    pub(crate) fn restart(&mut self, cx: &mut Context<Self>) {
        // The window is in the middle of the click that asks for this.
        cx.defer(|cx| {
            for window in cx.windows() {
                if let Some(window) = window.downcast::<Workspace>() {
                    let _ = window.update(cx, |workspace, _, _| workspace.keep_tabs());
                }
            }
        });
        self.install(&[]);
    }

    /// Runs the setup once. One that gives up is tried again after the next check.
    fn install(&mut self, more: &[&str]) {
        if let State::Ready(ready) = std::mem::replace(&mut self.state, State::Idle) {
            let mode = if self.everyone {
                "/ALLUSERS"
            } else {
                "/CURRENTUSER"
            };
            ready.install(self.source, &[&[mode], more].concat());
        }
    }
}
