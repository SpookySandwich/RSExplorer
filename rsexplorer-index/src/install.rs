//! Installing and removing the service (run elevated, once): the service executable is copied to
//! Program Files, where only administrators can change it (a LocalSystem service must never run a
//! file its users could replace), registered to start with Windows, and told who may query it.

use crate::names;
use crate::win::{self, Key, os_error, wide};
use std::fs;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NOT_ACTIVE,
};
use windows::Win32::Storage::FileSystem::{
    MOVE_FILE_FLAGS, MOVEFILE_DELAY_UNTIL_REBOOT, MOVEFILE_REPLACE_EXISTING, MoveFileExW,
};
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService, CreateServiceW, DeleteService,
    OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_ACTION, SC_ACTION_NONE, SC_ACTION_RESTART, SC_HANDLE,
    SC_MANAGER_CONNECT, SC_MANAGER_CREATE_SERVICE, SERVICE_ALL_ACCESS, SERVICE_AUTO_START,
    SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO, SERVICE_CONTROL_STOP,
    SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONSW, SERVICE_REQUIRED_PRIVILEGES_INFOW, SERVICE_RUNNING, SERVICE_STATUS,
    SERVICE_STATUS_CURRENT_STATE, SERVICE_STOPPED, SERVICE_WIN32_OWN_PROCESS, StartServiceW,
};
use windows::core::{PCWSTR, PWSTR};

/// What installing and removing ask of Windows' service manager and of the service's registry key: [`Windows`], or a
/// test's own.
trait Manager {
    /// An open service.
    type Service;
    /// The service, if it is registered.
    ///
    /// # Errors
    ///
    /// When it can't be opened for any reason but that it isn't installed.
    fn open(&self) -> io::Result<Option<Self::Service>>;
    /// Stops it and waits until it has; one that isn't running is left as it is.
    ///
    /// # Errors
    ///
    /// When it refuses to stop, or hasn't stopped within a minute.
    fn stop(&self, service: &Self::Service) -> io::Result<()>;
    /// Starts it and waits until it runs.
    ///
    /// # Errors
    ///
    /// When it can't be started, stops before it runs, or doesn't run within a minute.
    fn start(&self, service: &Self::Service) -> io::Result<()>;
    /// Registers the service, to run `exe` at startup as LocalSystem.
    ///
    /// # Errors
    ///
    /// When Windows refuses, as when another service goes by its name already.
    fn create(&self, exe: &Path) -> io::Result<Self::Service>;
    /// Makes `service` run `exe` at startup, restart after a crash, and hold only the privileges it uses.
    ///
    /// # Errors
    ///
    /// When Windows refuses any of these settings.
    fn configure(&self, service: &Self::Service, exe: &Path) -> io::Result<()>;
    /// Removes `service` from Windows' list, with what it recorded: it goes once it has stopped and nothing has it
    /// open.
    ///
    /// # Errors
    ///
    /// When Windows refuses.
    fn delete(&self, service: Self::Service) -> io::Result<()>;
    /// The users (SIDs) who may use the service besides administrators; none when it records nothing.
    ///
    /// # Errors
    ///
    /// When the list is there but can't be read.
    fn users(&self) -> io::Result<Vec<String>>;
    /// Records who may use the service.
    ///
    /// # Errors
    ///
    /// When the list can't be written.
    fn set_users(&self, users: &[String]) -> io::Result<()>;
}

/// Where the service is installed and keeps its data: Program Files and LocalSystem's local app data
/// ([`Places::windows`]), or a test's folders.
struct Places {
    /// The folder its executable is installed in.
    dir: PathBuf,
    /// The folder that holds its snapshots and log.
    data: PathBuf,
}

impl Places {
    /// Where Windows has them.
    ///
    /// # Errors
    ///
    /// When Windows can't say where they are.
    fn windows() -> io::Result<Places> {
        Ok(Places {
            dir: win::program_files()?.join(names::FOLDER),
            data: win::data_dir()?,
        })
    }

    fn exe(&self) -> PathBuf {
        self.dir.join(names::EXE)
    }
}

/// The error of a program that needs an administrator, and isn't run as one.
fn not_elevated() -> io::Error {
    io::Error::from_raw_os_error(windows::Win32::Foundation::ERROR_ELEVATION_REQUIRED.0.cast_signed())
}

/// Installs (or updates) the service and starts it. The user `allow` is added to those who may use it.
///
/// # Errors
///
/// When this isn't run as an administrator, `allow` isn't the user signed in to this PC, or any step fails. What was
/// new is then removed again.
pub(crate) fn install(allow: Option<&str>) -> io::Result<()> {
    if !win::is_elevated() {
        return Err(not_elevated());
    }
    if let Some(user) = allow {
        // Anyone can write the arguments of an elevated program: only the user who is signed in may be allowed.
        only_signed_in(user, &win::interactive_user_sid()?)?;
    }
    put_in_place(&Windows::open()?, &Places::windows()?, &std::env::current_exe()?, allow)
}

/// Refuses a SID that isn't the user signed in to this PC.
///
/// # Errors
///
/// `PermissionDenied` when it isn't.
fn only_signed_in(user: &str, signed_in: &str) -> io::Result<()> {
    if user.eq_ignore_ascii_case(signed_in) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "only the user signed in to this PC can be allowed",
        ))
    }
}

/// `install`'s work: puts `exe` in place as the service, lets `allow` use it, and starts it. A service there is
/// stopped and updated.
///
/// # Errors
///
/// When a step fails. A service that wasn't there before is then gone again.
fn put_in_place<M: Manager>(manager: &M, places: &Places, exe: &Path, allow: Option<&str>) -> io::Result<()> {
    let existing = manager.open()?;
    // Read before stopping. An unreadable registration must not interrupt other accounts.
    let previous = if existing.is_some() {
        manager.users()?
    } else {
        Vec::new()
    };
    if let Some(service) = &existing {
        manager.stop(service)?;
    }
    let result = (|| {
        let target = places.exe();
        fs::create_dir_all(&places.dir)?;
        if !same_file(exe, &target) {
            retrying(|| fs::copy(exe, &target))?;
        }
        let fresh;
        let service = match &existing {
            Some(service) => service,
            None => {
                fresh = manager.create(&target)?;
                &fresh
            }
        };
        manager.configure(service, &target)?;
        let mut users = previous.clone();
        if let Some(user) = allow
            && win::is_sid(user)
            && !users.iter().any(|sid| sid.eq_ignore_ascii_case(user))
        {
            users.push(user.to_owned());
        }
        manager.set_users(&users)?;
        manager.start(service)
    })();
    if result.is_err() {
        // Never leave a new account opted in if starting its index failed.
        if let Some(service) = &existing {
            let _ = manager.set_users(&previous);
            let _ = manager.start(service);
        } else {
            let _ = remove(manager, places, exe);
        }
    }
    result
}

/// Disables Fast search for the signed-in account.
///
/// # Errors
///
/// When permission is denied or the service cannot be updated or removed.
pub(crate) fn disable(user: &str) -> io::Result<()> {
    if !win::is_elevated() {
        return Err(not_elevated());
    }
    only_signed_in(user, &win::interactive_user_sid()?)?;
    disable_for(&Windows::open()?, &Places::windows()?, &std::env::current_exe()?, user)
}

/// The service reads its access list when opening the pipe. Restart only when the list changes,
/// keeping the existing index for any remaining accounts.
///
/// # Errors
///
/// When Windows cannot apply the change. Try to restore the previous registration on failure.
fn disable_for<M: Manager>(manager: &M, places: &Places, own: &Path, user: &str) -> io::Result<()> {
    let Some(service) = manager.open()? else {
        return Ok(());
    };
    let users = manager.users()?;
    let mut remaining = users.clone();
    remaining.retain(|sid| !sid.eq_ignore_ascii_case(user));
    if remaining == users {
        return Ok(());
    }
    if remaining.is_empty() {
        drop(service);
        return remove(manager, places, own);
    }
    manager.stop(&service)?;
    if let Err(error) = manager.set_users(&remaining).and_then(|()| manager.start(&service)) {
        let _ = manager.set_users(&users);
        let _ = manager.start(&service);
        return Err(error);
    }
    Ok(())
}

/// Stops and removes the service, its snapshots and the installed executable.
///
/// # Errors
///
/// When this isn't run as an administrator, or something can't be removed. The rest is removed all the same.
pub(crate) fn uninstall() -> io::Result<()> {
    if !win::is_elevated() {
        return Err(not_elevated());
    }
    remove(&Windows::open()?, &Places::windows()?, &std::env::current_exe()?)
}

/// `uninstall`'s work. `own` is the executable this process runs.
///
/// # Errors
///
/// As [`uninstall`], with the first failure.
fn remove<M: Manager>(manager: &M, places: &Places, own: &Path) -> io::Result<()> {
    let service = manager.open().and_then(|service| match service {
        // Deleted even when it doesn't stop: it is gone with the next restart at the latest.
        Some(service) => {
            let stopped = manager.stop(&service);
            manager.delete(service).and(stopped)
        }
        None => Ok(()),
    });
    let data = retrying(|| match fs::remove_dir_all(&places.data) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    });
    let installed = remove_installed(&places.dir, own, &|path| {
        move_file(path, None, MOVEFILE_DELAY_UNTIL_REBOOT)
    });
    service.and(data).and(installed)
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// The command line the service manager runs: `target` quoted, then `service`. Built from the path's own
/// UTF-16 units, so a path that isn't valid Unicode names the same file.
fn service_command(target: &Path) -> Vec<u16> {
    let mut command: Vec<u16> = Vec::new();
    command.push(u16::from(b'"'));
    command.extend(target.as_os_str().encode_wide());
    command.push(u16::from(b'"'));
    command.extend(" service".encode_utf16());
    command.push(0);
    command
}

/// Retries `work` while what it touches is still in use (a just-stopped service's executable being released), for
/// about five seconds.
///
/// # Errors
///
/// What `work` fails with for any reason but a sharing violation, or still fails with after the retries.
fn retrying<T>(mut work: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut tries = 0;
    loop {
        match work() {
            Err(e) if tries < 50 && e.raw_os_error() == Some(32) => {
                tries += 1;
                thread::sleep(Duration::from_millis(100));
            }
            done => return done,
        }
    }
}

/// Deletes `dir` if nothing is left in it. A folder that still holds something stays, and that isn't a failure.
///
/// # Errors
///
/// When `dir` can't be deleted for any other reason, as when access to it is denied.
fn remove_if_empty(dir: &Path) -> io::Result<()> {
    match fs::remove_dir(dir) {
        Err(e) if !matches!(e.kind(), io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::NotFound) => Err(e),
        _ => Ok(()),
    }
}

/// Deletes the executable installed in `dir`, and the folder once nothing else is in it. `own` is the executable this
/// process runs, which can't be deleted: it is moved aside, and `at_restart` is asked to delete it at the next
/// restart, as is the folder if nothing is in it by then (a service installed there again before that puts its
/// executable back under its own name).
///
/// # Errors
///
/// When something can't be deleted.
fn remove_installed(dir: &Path, own: &Path, at_restart: &dyn Fn(&Path) -> io::Result<()>) -> io::Result<()> {
    let aside = dir.join(format!("{}.removed", names::EXE));
    if aside.exists() && !same_file(&aside, own) {
        retrying(|| fs::remove_file(&aside))?;
    }
    let exe = dir.join(names::EXE);
    if !same_file(&exe, own) {
        if exe.exists() {
            retrying(|| fs::remove_file(&exe))?;
        }
        return remove_if_empty(dir);
    }
    move_file(&exe, Some(&aside), MOVEFILE_REPLACE_EXISTING)?;
    at_restart(&aside)?;
    at_restart(dir)
}

/// Moves `from` to `to`, or deletes it when `to` is `None` and `flags` holds `MOVEFILE_DELAY_UNTIL_REBOOT` (which only
/// an administrator may ask, for a file or an empty folder).
///
/// # Errors
///
/// When Windows refuses the move.
fn move_file(from: &Path, to: Option<&Path>, flags: MOVE_FILE_FLAGS) -> io::Result<()> {
    let from = wide(from);
    let to = to.map(wide);
    // SAFETY: both paths end in a NUL and outlive the call; a null new name, with `MOVEFILE_DELAY_UNTIL_REBOOT`, is how
    // a delete at the next restart is asked for.
    unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            to.as_ref().map_or(PCWSTR::null(), |to| PCWSTR(to.as_ptr())),
            flags,
        )
    }
    .map_err(os_error)
}

/// An open handle from the service manager, closed when dropped.
struct Sc(SC_HANDLE);

impl Drop for Sc {
    fn drop(&mut self) {
        // SAFETY: the handle came from the service manager for this value alone, and is closed once.
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

/// Windows' service manager, and the service's registry key.
struct Windows(Sc);

impl Windows {
    /// Opens the service manager.
    ///
    /// # Errors
    ///
    /// When Windows refuses access to the service manager, as when this isn't run as an administrator.
    fn open() -> io::Result<Windows> {
        // SAFETY: both names are null (this computer, its active database): the call takes no pointer of ours.
        let manager = unsafe {
            OpenSCManagerW(
                PCWSTR::null(),
                PCWSTR::null(),
                SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE,
            )
        }
        .map_err(os_error)?;
        Ok(Windows(Sc(manager)))
    }
}

impl Manager for Windows {
    type Service = Sc;

    fn open(&self) -> io::Result<Option<Sc>> {
        let name = wide(names::SERVICE);
        // SAFETY: the manager is open; `name` ends in a NUL and outlives the call.
        match unsafe { OpenServiceW((self.0).0, PCWSTR(name.as_ptr()), SERVICE_ALL_ACCESS) } {
            Ok(service) => Ok(Some(Sc(service))),
            Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => Ok(None),
            Err(e) => Err(os_error(e)),
        }
    }

    fn stop(&self, service: &Sc) -> io::Result<()> {
        let mut status = SERVICE_STATUS::default();
        // SAFETY: `service` is open, and `status` is a local the call fills.
        match unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &raw mut status) } {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_SERVICE_NOT_ACTIVE.to_hresult() => return Ok(()),
            Err(e) => return Err(os_error(e)),
        }
        wait_until(|| state(service), SERVICE_STOPPED, None, Duration::from_secs(60))
    }

    fn start(&self, service: &Sc) -> io::Result<()> {
        // SAFETY: `service` is open, and no arguments are passed.
        match unsafe { StartServiceW(service.0, None) } {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => {}
            Err(e) => return Err(os_error(e)),
        }
        wait_until(
            || state(service),
            SERVICE_RUNNING,
            Some(SERVICE_STOPPED),
            Duration::from_secs(60),
        )
    }

    fn create(&self, exe: &Path) -> io::Result<Sc> {
        // Quoted, so a path with spaces can't be read as another program.
        let command = service_command(exe);
        let (name, display) = (wide(names::SERVICE), wide(names::DISPLAY_NAME));
        // SAFETY: the manager is open; `name`, `display` and `command` end in a NUL and outlive the call.
        let service = unsafe {
            CreateServiceW(
                (self.0).0,
                PCWSTR(name.as_ptr()),
                PCWSTR(display.as_ptr()),
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                PCWSTR(command.as_ptr()),
                PCWSTR::null(),
                None,
                PCWSTR::null(),
                PCWSTR::null(), // LocalSystem: reading volumes needs it
                PCWSTR::null(),
            )
        }
        .map_err(os_error)?;
        Ok(Sc(service))
    }

    fn configure(&self, service: &Sc, exe: &Path) -> io::Result<()> {
        let command = service_command(exe);
        // SAFETY: `service` is open; `command` ends in a NUL and outlives the call; the fields left as they are are
        // null.
        unsafe {
            ChangeServiceConfigW(
                service.0,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                PCWSTR(command.as_ptr()),
                PCWSTR::null(),
                None,
                PCWSTR::null(),
                PCWSTR::null(),
                PCWSTR::null(),
                PCWSTR::null(),
            )
        }
        .map_err(os_error)?;
        restart_after_a_crash(service)?;
        drop_privileges(service)?;
        Key::create(names::PARAMETERS)?.set_string(names::INSTALLED_VERSION, crate::VERSION)
    }

    fn delete(&self, service: Sc) -> io::Result<()> {
        // SAFETY: `service` is open.
        unsafe { DeleteService(service.0) }.map_err(os_error)
    }

    fn users(&self) -> io::Result<Vec<String>> {
        win::allowed_users()
    }

    fn set_users(&self, users: &[String]) -> io::Result<()> {
        let key = Key::create(names::PARAMETERS)?;
        key.set_strings(names::ALLOWED_USERS, users)?;
        // An account that is approved again later starts with the index on.
        let mut off = win::switched_off()?;
        off.retain(|sid| users.contains(sid));
        key.set_strings(names::SWITCHED_OFF, &off)
    }
}

/// The service's current state.
///
/// # Errors
///
/// When the service's status can't be read.
fn state(service: &Sc) -> io::Result<SERVICE_STATUS_CURRENT_STATE> {
    let mut status = SERVICE_STATUS::default();
    // SAFETY: `service` is open, and `status` is a local the call fills.
    unsafe { QueryServiceStatus(service.0, &raw mut status) }.map_err(os_error)?;
    Ok(status.dwCurrentState)
}

/// Waits for the service to reach `wanted`, or gives up as soon as it reaches `failed` instead (a start
/// that didn't take), or when `timeout` passes.
///
/// # Errors
///
/// `TimedOut` when the service reaches neither state within `timeout`, an error saying the service stopped
/// when it reaches `failed`, and any error from reading its state.
fn wait_until(
    mut state: impl FnMut() -> io::Result<SERVICE_STATUS_CURRENT_STATE>,
    wanted: SERVICE_STATUS_CURRENT_STATE,
    failed: Option<SERVICE_STATUS_CURRENT_STATE>,
    timeout: Duration,
) -> io::Result<()> {
    let started = Instant::now();
    loop {
        let now = state()?;
        if now == wanted {
            return Ok(());
        }
        if Some(now) == failed {
            return Err(io::Error::other("the service stopped before it started"));
        }
        if started.elapsed() > timeout {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the service didn't respond in time",
            ));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Has Windows start the service again after its first two crashes in a day.
///
/// # Errors
///
/// When Windows refuses the setting.
fn restart_after_a_crash(service: &Sc) -> io::Result<()> {
    let action = |kind, delay| SC_ACTION {
        Type: kind,
        Delay: delay,
    };
    let mut actions = [
        action(SC_ACTION_RESTART, 5_000),
        action(SC_ACTION_RESTART, 60_000),
        action(SC_ACTION_NONE, 0),
    ];
    let failure = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: 86_400,
        cActions: u32::try_from(actions.len()).unwrap_or(u32::MAX),
        lpsaActions: actions.as_mut_ptr(),
        ..Default::default()
    };
    // SAFETY: `service` is open; `failure` is a local that points to `actions`, with its length: both outlive the call.
    unsafe {
        ChangeServiceConfig2W(
            service.0,
            SERVICE_CONFIG_FAILURE_ACTIONS,
            Some((&raw const failure).cast()),
        )
    }
    .map_err(os_error)
}

/// The privileges the service keeps. Opening a volume takes membership in Administrators (LocalSystem has it), not a
/// privilege. Everything else LocalSystem holds (debug, impersonate, load driver, act as the OS…) is dropped.
///
/// glint opens files with the backup privilege, and this service opens none. Whether reading a volume needs it can only
/// be tried with an administrator's rights. It gives nothing that reading the whole volume doesn't.
const PRIVILEGES: [&str; 3] = [
    "SeChangeNotifyPrivilege",
    "SeBackupPrivilege",
    "SeManageVolumePrivilege",
];

/// Leaves the service only the privileges it uses.
///
/// # Errors
///
/// When Windows refuses the setting.
fn drop_privileges(service: &Sc) -> io::Result<()> {
    let mut privileges: Vec<u16> = Vec::new();
    for privilege in PRIVILEGES {
        privileges.extend(privilege.encode_utf16());
        privileges.push(0);
    }
    privileges.push(0);
    let required = SERVICE_REQUIRED_PRIVILEGES_INFOW {
        pmszRequiredPrivileges: PWSTR(privileges.as_mut_ptr()),
    };
    // SAFETY: `service` is open; `required` is a local that points to `privileges`, names each ending in a NUL with one
    // more NUL after the last, as the call reads them: both outlive the call.
    unsafe {
        ChangeServiceConfig2W(
            service.0,
            SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO,
            Some((&raw const required).cast()),
        )
    }
    .map_err(os_error)
}

#[cfg(test)]
mod tests;
