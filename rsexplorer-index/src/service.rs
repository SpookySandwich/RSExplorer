//! Running as a Windows service: the control dispatcher, reporting state to the service manager, and the run loop.

use crate::engine::{Accounts, Engine, Stop};
use crate::win::{self, Key, os_error, wide};
use crate::{names, pipe};
use std::io;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use windows::Win32::Foundation::{ERROR_CALL_NOT_IMPLEMENTED, NO_ERROR};
use windows::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_CONTROL_INTERROGATE,
    SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS,
    SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE, SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW,
    SERVICE_WIN32_OWN_PROCESS, SetServiceStatus, StartServiceCtrlDispatcherW,
};
use windows::core::{PCWSTR, PWSTR};

/// Runs the index until `stop` is set: answers on the pipe once it's listening (the drives fill
/// in as they're read), then stops the workers, which save their snapshots.
///
/// # Errors
///
/// When the data folder can't be found, or the pipe can't be served (`pipe::serve`).
fn run(stop: &Stop, ready: impl FnOnce()) -> io::Result<()> {
    // The pool's threads go through every name for each search: at high quality of service, so Windows
    // lets them use every core (win::high_qos). Built before anything uses it.
    let _ = rayon::ThreadPoolBuilder::new()
        .start_handler(|_| win::high_qos())
        .build_global();
    let allowed = win::allowed_users();
    let users = allowed.as_ref().map_or_else(|_| Vec::new(), Clone::clone);
    let accounts = Accounts::new(users, win::switched_off().unwrap_or_default(), |off| {
        Key::create(names::PARAMETERS)?.set_strings(names::SWITCHED_OFF, off)
    });
    let engine = Engine::start(win::data_dir()?, accounts);
    engine.log.line(&match &allowed {
        Ok(users) => format!("{} users besides administrators may use it", users.len()),
        Err(e) => format!("only administrators may use it: the list of users can't be read ({e})"),
    });
    let server = match pipe::serve(engine.clone(), &allowed.unwrap_or_default()) {
        Ok(server) => server,
        Err(e) => {
            engine.log.line(&format!("can't open the pipe: {e}"));
            engine.stop();
            return Err(e);
        }
    };
    ready();
    stop.wait();
    server.stop();
    engine.stop();
    Ok(())
}

struct Control {
    status: SERVICE_STATUS_HANDLE,
    stop: Arc<Stop>,
}

// SAFETY: the handle is a token the service manager hands out, good on any thread.
unsafe impl Send for Control {}

/// What the control handler needs, set once by `service_main`. The service manager calls the handler on a thread
/// of its own, and a static keeps that free of the raw context pointer the handler could take instead.
static CONTROL: OnceLock<Mutex<Control>> = OnceLock::new();

fn report(status: SERVICE_STATUS_HANDLE, state: SERVICE_STATUS_CURRENT_STATE, exit: u32, wait_hint: u32) {
    let accepted = if state == SERVICE_RUNNING {
        SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
    } else {
        0
    };
    let status_info = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: accepted,
        dwWin32ExitCode: exit,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: wait_hint,
    };
    // SAFETY: the handle goes by value (one the service manager no longer knows makes the call fail), and `status_info`
    // is a local.
    unsafe {
        let _ = SetServiceStatus(status, &raw const status_info);
    }
}

/// Hands the process to the service manager; returns when the service has stopped.
///
/// # Errors
///
/// When the service manager refuses the dispatch, as when this isn't started as a service.
pub(crate) fn dispatch() -> io::Result<()> {
    let mut name = wide(names::SERVICE);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name.as_mut_ptr()),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    // SAFETY: `table` ends with the empty entry the call reads up to, and its one name ends in a NUL; both outlive the
    // call, which returns only once the service has stopped.
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }.map_err(os_error)
}

/// The service's main function: the service manager calls it, on a thread of its own, once `dispatch` has connected.
///
/// # Safety
/// For the service control dispatcher to call.
unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    let name = wide(names::SERVICE);
    // SAFETY: `name` ends in a NUL and outlives the call; `control` takes no context, so none is given.
    let Ok(status) = (unsafe { RegisterServiceCtrlHandlerExW(PCWSTR(name.as_ptr()), Some(control), None) }) else {
        return;
    };
    let stop = Arc::new(Stop::default());
    let _ = CONTROL.set(Mutex::new(Control {
        status,
        stop: stop.clone(),
    }));
    report(status, SERVICE_START_PENDING, 0, 10_000);
    let result = run(&stop, || {
        report(status, SERVICE_RUNNING, 0, 0);
    });
    let exit = match result {
        Ok(()) => 0,
        Err(e) => e.raw_os_error().map_or(1, i32::cast_unsigned),
    };
    report(status, SERVICE_STOPPED, exit, 0);
}

/// What the service manager asks of the running service: to stop (at shutdown too), or how it is.
///
/// # Safety
/// For the service manager to call, as the handler `service_main` registers.
unsafe extern "system" fn control(
    code: u32,
    _kind: u32,
    _data: *mut core::ffi::c_void,
    _context: *mut core::ffi::c_void,
) -> u32 {
    match code {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            if let Some(control) = CONTROL.get() {
                let control = control.lock().unwrap_or_else(PoisonError::into_inner);
                // Saving snapshots takes a moment on big drives.
                report(control.status, SERVICE_STOP_PENDING, 0, 30_000);
                control.stop.set();
            }
            NO_ERROR.0
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR.0,
        _ => ERROR_CALL_NOT_IMPLEMENTED.0,
    }
}
