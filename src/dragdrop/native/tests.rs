//! Drive the real registered drop target on a private non-input desktop.
//! No cursor movement, clipboard access, or messages to other applications.

use gpui::{Application, AsyncApp};
use gpui_windows::WindowsPlatform;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    rc::Rc,
    sync::mpsc,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, POINTL, RECT, WPARAM},
        Graphics::Gdi::ClientToScreen,
        System::{
            Ole::{DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE},
            StationsAndDesktops::{CreateDesktopW, SetThreadDesktop},
            SystemServices::{MK_CONTROL, MK_LBUTTON},
        },
        UI::WindowsAndMessaging::{SendMessageW, WM_DPICHANGED},
    },
    core::{HSTRING, PCWSTR},
};

const CHILD: &str = "RSEXPLORER_DRAG_TEST_CHILD";

#[test]
#[ignore = "requires an interactive Windows session with private desktop support"]
fn registered_target_follows_dpi_and_uses_the_innermost_folder() {
    if env::var_os(CHILD).is_some() {
        run_isolated();
        return;
    }
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let root = env::temp_dir().join(format!("rsexplorer-window-drag-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let root = Scratch(root);
    let mut child = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            std::thread::current().name().unwrap(),
            "--ignored",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env("LOCALAPPDATA", &root.0)
        .current_dir(&root.0)
        .spawn()
        .unwrap();
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        if start.elapsed() > Duration::from_secs(40) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("Timed out while testing the registered drop target");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        fs::read(root.0.join(r"Destination\Folder\Sample Ω.txt")).unwrap(),
        b"Sample"
    );
    assert_eq!(fs::read(root.0.join("Sample Ω.txt")).unwrap(), b"Sample");
    assert!(!root.0.join(r"Destination\Sample Ω.txt").exists());
}

fn run_isolated() {
    let name = HSTRING::from(format!("RSExplorerDragTest_{}", std::process::id()));
    // Leave the test thread on this desktop until process exit.
    unsafe {
        let desktop =
            CreateDesktopW(&name, PCWSTR::null(), None, Default::default(), 0xff, None).unwrap();
        SetThreadDesktop(desktop).unwrap();
    }
    let root = env::current_dir().unwrap();
    let destination = root.join("Destination");
    fs::create_dir(&destination).unwrap();
    fs::create_dir(destination.join("Folder")).unwrap();
    fs::write(root.join("Sample Ω.txt"), b"Sample").unwrap();

    let (tx, rx) = mpsc::channel();
    let platform = WindowsPlatform::new(false).unwrap();
    Application::with_platform(Rc::new(platform)).run(move |cx| {
        crate::windows_ui::init(cx);
        let window =
            crate::windows_ui::open_workspace(cx, Some(destination), None, None, false).unwrap();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let hwnd = window
                .update(cx, |_, window, _| crate::owner_hwnd(window).unwrap())
                .unwrap();
            let result = check(cx, HWND(hwnd as _), &root).await;
            tx.send(result).unwrap();
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    rx.recv().unwrap().unwrap();
}

async fn check(cx: &mut AsyncApp, hwnd: HWND, root: &Path) -> Result<(), String> {
    let target = crate::shell::drag::TEST_TARGET
        .take()
        .ok_or("No target was registered")?;
    let data = crate::shell::items::data(&[root.join("Sample Ω.txt")])?;
    let allowed = DROPEFFECT_MOVE | DROPEFFECT_COPY | DROPEFFECT_LINK;
    let fail = |e: windows::core::Error| e.to_string();
    for dpi in [96, 120, 144, 192] {
        let rect = RECT {
            left: 0,
            top: 0,
            right: 1100 * dpi / 96,
            bottom: 670 * dpi / 96,
        };
        unsafe {
            SendMessageW(
                hwnd,
                WM_DPICHANGED,
                Some(WPARAM(dpi as usize * 65537)),
                Some(LPARAM((&rect as *const RECT) as isize)),
            );
        }
        cx.background_executor()
            .timer(Duration::from_millis(430))
            .await;
        let at = |x: i32, y: i32| {
            let mut pt = POINT {
                x: x * dpi / 96,
                y: y * dpi / 96,
            };
            unsafe { ClientToScreen(hwnd, &mut pt) }
                .ok()
                .map_err(fail)?;
            Ok::<_, String>(POINTL { x: pt.x, y: pt.y })
        };
        let mut effect = allowed;
        unsafe { target.DragEnter(&data, MK_LBUTTON, at(510, 105)?, &mut effect) }.map_err(fail)?;
        if effect != DROPEFFECT_MOVE {
            return Err(format!("Toolbar returned {effect:?} at {dpi} DPI"));
        }
        effect = allowed;
        unsafe { target.DragOver(MK_LBUTTON, at(457, 460)?, &mut effect) }.map_err(fail)?;
        if effect != DROPEFFECT_MOVE {
            return Err(format!("Background returned {effect:?} at {dpi} DPI"));
        }
        effect = allowed;
        let row = at(457, 178)?;
        unsafe { target.DragOver(MK_LBUTTON | MK_CONTROL, row, &mut effect) }.map_err(fail)?;
        if effect != DROPEFFECT_COPY {
            return Err(format!("Folder returned {effect:?} at {dpi} DPI"));
        }
        cx.background_executor()
            .timer(Duration::from_millis(60))
            .await;
        if dpi == 192 {
            effect = allowed;
            unsafe { target.Drop(&data, MK_CONTROL, row, &mut effect) }.map_err(fail)?;
            if effect != DROPEFFECT_COPY {
                return Err(format!("Drop returned {effect:?}"));
            }
            for _ in 0..30 {
                if root.join(r"Destination\Folder\Sample Ω.txt").is_file() {
                    return Ok(());
                }
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
            return Err("The copy did not land inside the folder row".into());
        }
        unsafe { target.DragLeave() }.map_err(fail)?;
    }
    Err("No drop attempted".into())
}
