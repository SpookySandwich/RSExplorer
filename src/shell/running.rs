//! What is still being done when a window closes. Explorer goes on with a copy whose window is
//! gone, so the process stays until everything that was started in it has come to its end.

use std::{
    cell::RefCell,
    sync::atomic::{AtomicUsize, Ordering},
};
use windows::{
    Win32::{System::Com::IDataObject, UI::Shell::IDataObjectAsyncCapability},
    core::Interface,
};

static COUNT: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// The drops that went on after they were handed over.
    static DROPS: RefCell<Vec<IDataObjectAsyncCapability>> = const { RefCell::new(Vec::new()) };
}

/// One operation, from before it starts until it is done. It can end on another thread.
pub(crate) struct Running(());

impl Running {
    pub(crate) fn start() -> Self {
        COUNT.fetch_add(1, Ordering::SeqCst);
        Self(())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        COUNT.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Windows copies what was dropped on a thread of its own, and tells the data when it is done.
/// Called on the thread of the windows.
pub(super) fn dropped(data: &IDataObject) {
    if let Ok(drop) = data.cast() {
        DROPS.with(|drops| drops.borrow_mut().push(drop));
    }
}

/// Whether anything is still being done. Called on the thread of the windows.
pub(crate) fn any() -> bool {
    // Asking another program can let a message in that adds one, so the list is not held.
    let mut drops = DROPS.with(RefCell::take);
    drops.retain(|drop| unsafe { drop.InOperation() }.is_ok_and(|busy| busy.as_bool()));
    let busy = !drops.is_empty();
    DROPS.with(|list| list.borrow_mut().append(&mut drops));
    busy || COUNT.load(Ordering::SeqCst) > 0 || dialog_open()
}

/// Whether a dialog of Windows' own is still open here, such as a Properties sheet. It has a
/// thread to itself that nobody is told of.
fn dialog_open() -> bool {
    use windows::{
        Win32::{
            Foundation::{HWND, LPARAM},
            System::Threading::GetCurrentProcessId,
            UI::WindowsAndMessaging::{
                EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible,
            },
        },
        core::BOOL,
    };
    unsafe extern "system" fn look(window: HWND, found: LPARAM) -> BOOL {
        let mut process = 0;
        let mut class = [0u16; 16];
        let length = unsafe {
            GetWindowThreadProcessId(window, Some(&mut process));
            if process != GetCurrentProcessId() || !IsWindowVisible(window).as_bool() {
                return true.into();
            }
            GetClassNameW(window, &mut class)
        };
        let dialog = String::from_utf16_lossy(&class[..length.max(0) as usize]) == "#32770";
        if dialog {
            // The flag outlives the call that lists the windows.
            unsafe { *(found.0 as *mut bool) = true };
        }
        (!dialog).into()
    }
    let mut found = false;
    // Stopping at the first one counts as an error.
    let _ = unsafe { EnumWindows(Some(look), LPARAM(&raw mut found as isize)) };
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_operation_counts_until_it_ends_on_any_thread() {
        let first = Running::start();
        assert!(any());
        std::thread::spawn(move || drop(first)).join().unwrap();
        let second = Running::start();
        assert!(any());
        drop(second);
    }
}
