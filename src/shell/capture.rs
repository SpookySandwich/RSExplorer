//! A private desktop isolates input and windows, but still shares the user's
//! shell, desktop settings and files. The screenshot driver only observes UI.
//! It must see our ready signal before it can send any input. Report an
//! unexpected command even when its error UI is gone by the next capture.
use std::{
    io,
    rc::Rc,
    sync::{Arc, Weak},
};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent};
use windows::Win32::UI::{
    Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
    WindowsAndMessaging::{WM_APP, WM_NCDESTROY},
};
use windows::core::HSTRING;

const SESSION: &str = "RSEXPLORER_CAPTURE_SESSION";

fn signal(session: &str, state: &str) -> io::Result<()> {
    let name = HSTRING::from(format!("Local\\RSExplorerCapture_{session}_{state}"));
    unsafe {
        let event = OpenEventW(EVENT_MODIFY_STATE, false, &name).map_err(io::Error::other)?;
        let result = SetEvent(event);
        let _ = CloseHandle(event);
        result.map_err(io::Error::other)
    }
}

/// Whether a screenshot driver started this process.
pub(crate) fn active() -> bool {
    std::env::var_os(SESSION).is_some()
}

/// Whether this is a comparison build that was given made-up pins, for pictures and recordings.
/// It shows nothing else of what the user has pinned, synced or typed, and adds nothing to it.
pub(crate) fn made_up() -> bool {
    cfg!(feature = "comparison") && std::env::var_os("RSEXPLORER_COMPARE_PLACES").is_some()
}

/// Whether this comparison build waits for requests without a window, as the default file manager
/// does from sign-in on, though nothing is registered with Windows.
pub(crate) fn stays() -> bool {
    cfg!(feature = "comparison") && std::env::var_os("RSEXPLORER_COMPARE_STAYS").is_some()
}

pub(crate) fn ready() -> io::Result<()> {
    if let Ok(session) = std::env::var(SESSION) {
        signal(&session, "ready")?;
    }
    Ok(())
}

// The capture driver shares this window's test keyboard state. It may
// release Ctrl only after the app has read the preceding key messages.
// A *posted* marker follows those messages. A synchronous SendMessage
// would jump the queue. This subclass exists only on capture windows.
const INPUT_MARKER: u32 = WM_APP + 0x194;

pub(crate) fn observe_input(window: HWND) {
    if let Ok(session) = std::env::var(SESSION)
        && unsafe { SetWindowSubclass(window, Some(acknowledge), INPUT_MARKER as usize, 0) }
            .as_bool()
    {
        let _ = signal(&session, "ordered");
    }
}

unsafe extern "system" fn acknowledge(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if message == INPUT_MARKER {
        if let Ok(session) = std::env::var(SESSION) {
            let _ = signal(&session, "processed");
        }
        return LRESULT(0);
    }
    if message == WM_NCDESTROY {
        let _ = unsafe { RemoveWindowSubclass(window, Some(acknowledge), id) };
    }
    unsafe { DefSubclassProc(window, message, w, l) }
}

/// The Open with / cloud and extension queries run independently. Keep a
/// reference through each UI callback so a captured image can distinguish
/// a stable popup from an early frame. Never wake a later popup on dismissal.
pub(crate) struct MenuProbe {
    owner: Weak<()>,
    session: String,
}

impl MenuProbe {
    pub(crate) fn begin(owner: &Arc<()>) -> Option<Rc<Self>> {
        let session = std::env::var(SESSION).ok()?;
        Some(Rc::new(Self {
            owner: Arc::downgrade(owner),
            session,
        }))
    }
}

impl Drop for MenuProbe {
    fn drop(&mut self) {
        if self.owner.strong_count() != 0 {
            let _ = signal(&self.session, "menu");
        }
    }
}

/// DPI captures can emulate an entire display in the client of a test
/// window, including displays smaller or larger than the physical monitor.
/// An interactive launch always uses the monitor's real work area.
pub(crate) fn client_work_area() -> bool {
    std::env::var_os(SESSION).is_some()
        && std::env::var("RSEXPLORER_TEST_WORK_AREA").as_deref() == Ok("client")
}

pub(crate) fn allow_operation(label: &str) -> Result<(), String> {
    if let Ok(session) = std::env::var(SESSION) {
        let _ = signal(&session, "blocked");
        return Err(format!("Blocked during screenshot capture: {label}"));
    }
    Ok(())
}
