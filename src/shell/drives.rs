//! Windows' own news of drives, from where File Explorer has it: one that was plugged in or mapped,
//! one that is gone, another disc or card in it, and another name.
use super::Apartment;
use std::{cell::RefCell, thread};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM},
        System::{Com::CoTaskMemFree, LibraryLoader::GetModuleHandleW},
        UI::{
            Shell::{
                Common::ITEMIDLIST, FOLDERID_ComputerFolder, KF_FLAG_DEFAULT, SHCNE_DRIVEADD,
                SHCNE_DRIVEREMOVED, SHCNE_ID, SHCNE_MEDIAINSERTED, SHCNE_MEDIAREMOVED,
                SHCNE_RENAMEFOLDER, SHCNRF_NewDelivery, SHCNRF_ShellLevel,
                SHChangeNotification_Lock, SHChangeNotification_Unlock, SHChangeNotifyDeregister,
                SHChangeNotifyEntry, SHChangeNotifyRegister, SHGetKnownFolderIDList,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
                HWND_MESSAGE, MSG, PostMessageW, PostQuitMessage, RegisterClassW, WINDOW_EX_STYLE,
                WINDOW_STYLE, WM_APP, WM_CLOSE, WNDCLASSW,
            },
        },
    },
    core::{PCWSTR, w},
};

/// Posted by the Shell.
const NEWS: u32 = WM_APP + 1;

thread_local! {
    static TELL: RefCell<Option<async_channel::Sender<()>>> = const { RefCell::new(None) };
}

/// Hears of drives for as long as it is kept.
pub(crate) struct News {
    heard: async_channel::Receiver<()>,
    window: isize,
}

impl News {
    /// Starts to listen, on a thread that waits for Windows and does nothing else.
    pub(crate) async fn listen() -> Option<Self> {
        let (ready, started) = futures_channel::oneshot::channel();
        // Much can happen at once. One look at the drives is enough for all of it.
        let (tell, heard) = async_channel::bounded(1);
        thread::Builder::new()
            .name("rsexplorer-drives".into())
            .spawn(move || {
                let _ = wait(tell, |window| ready.send(window.0 as isize).is_ok());
            })
            .ok()?;
        let window = started.await.ok()?;
        Some(Self { heard, window })
    }

    /// Returns when something has happened to a drive. False when nothing will be heard any more.
    pub(crate) async fn next(&self) -> bool {
        self.heard.recv().await.is_ok()
    }
}

impl Drop for News {
    fn drop(&mut self) {
        let window = HWND(self.window as *mut _);
        let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
}

/// Waits for Windows until the window is closed. `ready` says whether anybody is there to close it.
fn wait(
    tell: async_channel::Sender<()>,
    ready: impl FnOnce(HWND) -> bool,
) -> windows::core::Result<()> {
    let Ok(_apartment) = Apartment::initialize() else {
        return Ok(());
    };
    TELL.set(Some(tell));
    unsafe {
        let class = w!("RSExplorerDrives");
        let instance = GetModuleHandleW(None)?.into();
        // Registered already after the first time, which is as good.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(hear),
            hInstance: instance,
            lpszClassName: class,
            ..Default::default()
        });
        let window = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            PCWSTR::null(),
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance),
            None,
        )?;
        let computer =
            SHGetKnownFolderIDList(&FOLDERID_ComputerFolder, KF_FLAG_DEFAULT.0 as u32, None)
                .inspect_err(|_| {
                    let _ = DestroyWindow(window);
                })?;
        let kinds = SHCNE_DRIVEADD.0
            | SHCNE_DRIVEREMOVED.0
            | SHCNE_MEDIAINSERTED.0
            | SHCNE_MEDIAREMOVED.0
            | SHCNE_RENAMEFOLDER.0;
        let registration = SHChangeNotifyRegister(
            window,
            SHCNRF_ShellLevel | SHCNRF_NewDelivery,
            kinds as i32,
            NEWS,
            1,
            &SHChangeNotifyEntry {
                pidl: computer,
                fRecursive: false.into(),
            },
        );
        CoTaskMemFree(Some(computer.cast()));
        if !ready(window) {
            let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
        if registration != 0 {
            let _ = SHChangeNotifyDeregister(registration);
        }
        let _ = DestroyWindow(window);
    }
    TELL.set(None);
    Ok(())
}

unsafe extern "system" fn hear(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        NEWS => {
            // What exactly happened does not matter, but Windows keeps the news until it is read.
            let mut items: *mut *mut ITEMIDLIST = std::ptr::null_mut();
            let mut kind = SHCNE_ID::default().0 as i32;
            unsafe {
                let lock = SHChangeNotification_Lock(
                    HANDLE(wparam.0 as *mut _),
                    lparam.0 as u32,
                    Some(&mut items),
                    Some(&mut kind),
                );
                let _ = SHChangeNotification_Unlock(lock);
            }
            TELL.with_borrow(|tell| {
                if let Some(tell) = tell {
                    let _ = tell.try_send(());
                }
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            // The Shell is told first that nobody listens any more, and the window goes after that.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
        time::{Duration, Instant},
    };
    use windows::Win32::UI::Shell::{SHCNF_FLUSH, SHCNF_PATHW, SHChangeNotify};

    fn within<T>(limit: Duration, future: impl Future<Output = T>) -> Option<T> {
        let mut future = pin!(future);
        let until = Instant::now() + limit;
        let mut context = Context::from_waker(Waker::noop());
        while Instant::now() < until {
            if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
                return Some(value);
            }
            thread::sleep(Duration::from_millis(10));
        }
        None
    }

    /// Says itself what Windows says when a drive is plugged in, of the one that is always there.
    #[test]
    fn a_new_drive_is_heard_of_and_listening_ends_with_the_listener() {
        let long = Duration::from_secs(10);
        let news = within(long, News::listen())
            .expect("the listener starts")
            .expect("Windows takes the listener");
        assert_eq!(within(Duration::from_millis(100), news.next()), None);
        let drive = w!("C:\\");
        unsafe {
            SHChangeNotify(
                SHCNE_DRIVEADD,
                SHCNF_PATHW | SHCNF_FLUSH,
                Some(drive.as_ptr().cast()),
                None,
            );
        }
        assert_eq!(within(long, news.next()), Some(true));
        let heard = news.heard.clone();
        drop(news);
        // A second item can have been waiting.
        assert_eq!(
            within(long, async { while heard.recv().await.is_ok() {} }),
            Some(())
        );
    }
}
