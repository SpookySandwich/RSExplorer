//! Exercise Windows' actual UI Automation bridge against the shipping binary.
//! This test never sends physical input or changes the user's active desktop.
#![cfg(windows)]

use std::{
    env, fs, iter,
    mem::size_of,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            StationsAndDesktops::{
                CloseDesktop, CreateDesktopW, EnumDesktopWindows, GetThreadDesktop, HDESK,
                SetThreadDesktop,
            },
            Threading::{
                CREATE_UNICODE_ENVIRONMENT, CreateProcessW, GetCurrentThreadId,
                PROCESS_INFORMATION, STARTUPINFOW, TerminateProcess, WaitForSingleObject,
            },
            Variant::VARIANT,
        },
        UI::{
            Accessibility::*,
            WindowsAndMessaging::{
                GetClientRect, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WA_ACTIVE,
                WM_ACTIVATE, WM_KEYDOWN, WM_KEYUP, WM_MOUSEWHEEL,
            },
        },
    },
    core::{BOOL, HSTRING, PCWSTR, PWSTR, Result},
};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Session {
    desktop: HDESK,
    previous: HDESK,
    child: PROCESS_INFORMATION,
    com: bool,
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            if self.com {
                CoUninitialize();
            }
            if !self.child.hProcess.is_invalid() {
                let _ = TerminateProcess(self.child.hProcess, 0);
                WaitForSingleObject(self.child.hProcess, 5000);
                let _ = CloseHandle(self.child.hProcess);
                let _ = CloseHandle(self.child.hThread);
            }
            let _ = SetThreadDesktop(self.previous);
            let _ = CloseDesktop(self.desktop);
        }
    }
}

fn eventually<T>(description: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "Timed out waiting for {description}"
        );
        thread::sleep(Duration::from_millis(40));
    }
}

impl Session {
    fn start(root: &Path) -> Result<Self> {
        // Inherit the machine's runtime paths but isolate preferences and caches.
        let mut environment = Vec::new();
        let mut isolated = false;
        for (name, value) in env::vars_os() {
            let value = if name.eq_ignore_ascii_case("LOCALAPPDATA") {
                isolated = true;
                root.as_os_str()
            } else {
                &value
            };
            environment.extend(
                name.encode_wide()
                    .chain([61])
                    .chain(value.encode_wide())
                    .chain([0]),
            );
        }
        assert!(isolated, "LOCALAPPDATA must point at the test profile");
        environment.push(0);
        let name = HSTRING::from(format!("RSExplorerSelection_{}", std::process::id()));
        let exe = HSTRING::from(env!("CARGO_BIN_EXE_rsexplorer"));
        let command = format!(
            r#""{exe}" --no-activate "{}""#,
            root.join("Files").display()
        );
        let mut command: Vec<_> = command.encode_utf16().chain(iter::once(0)).collect();
        let mut desktop: Vec<_> = name.iter().copied().chain([0]).collect();
        unsafe {
            let mut session = Self {
                previous: GetThreadDesktop(GetCurrentThreadId())?,
                desktop: CreateDesktopW(
                    &name,
                    PCWSTR::null(),
                    None,
                    Default::default(),
                    0xff,
                    None,
                )?,
                child: Default::default(),
                com: false,
            };
            SetThreadDesktop(session.desktop)?;
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            session.com = true;
            let startup = STARTUPINFOW {
                cb: size_of::<STARTUPINFOW>() as u32,
                lpDesktop: PWSTR(desktop.as_mut_ptr()),
                ..Default::default()
            };
            CreateProcessW(
                &exe,
                Some(PWSTR(command.as_mut_ptr())),
                None,
                None,
                false,
                CREATE_UNICODE_ENVIRONMENT,
                Some(environment.as_ptr().cast()),
                &HSTRING::from(root.as_os_str()),
                &startup,
                &mut session.child,
            )?;
            Ok(session)
        }
    }

    fn window(&self) -> HWND {
        unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> BOOL {
            unsafe {
                let (expected, found) = &mut *(data.0 as *mut (u32, Option<HWND>));
                let mut pid = 0;
                let mut rect = RECT::default();
                GetWindowThreadProcessId(window, Some(&mut pid));
                if pid == *expected
                    && IsWindowVisible(window).as_bool()
                    && GetClientRect(window, &mut rect).is_ok()
                    && rect.right > 400
                {
                    *found = Some(window);
                }
                true.into()
            }
        }
        eventually("the private test window", || {
            let mut target = (self.child.dwProcessId, None::<HWND>);
            let _ = unsafe {
                EnumDesktopWindows(
                    Some(self.desktop),
                    Some(visit),
                    LPARAM(&mut target as *mut _ as isize),
                )
            };
            target.1
        })
    }
}

#[test]
#[ignore = "requires Windows UI Automation, a private desktop and a graphics device"]
fn selection_and_keyboard_focus_are_independent() -> Result<()> {
    let temp = env::temp_dir().join(format!("RSExplorerSelection-{}", std::process::id()));
    fs::create_dir(&temp).unwrap();
    let temp = Fixture(temp);
    let files = temp.0.join("Files");
    fs::create_dir(&files).unwrap();
    const COUNT: i32 = 120;
    for i in 0..COUNT {
        fs::create_dir(files.join(format!("Sample {i:03}"))).unwrap();
    }
    let session = Session::start(&temp.0)?;
    let window = session.window();
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let rows = automation.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(UIA_ListItemControlTypeId.0),
        )?;
        let list = eventually("the first three file rows", || {
            let root = automation.ElementFromHandle(window).ok()?;
            let children = root.FindAll(TreeScope_Descendants, &rows).ok()?;
            (children.Length().ok()? >= 3).then_some(children)
        });
        let row = |i| list.GetElement(i).unwrap();
        // Send the activation notification only after GPUI has mounted the
        // list. This keeps focus local to the private window.
        PostMessageW(
            Some(window),
            WM_ACTIVATE,
            WPARAM(WA_ACTIVE as usize),
            LPARAM(0),
        )?;
        let item = |i| {
            row(i)
                .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                    UIA_SelectionItemPatternId,
                )
                .unwrap()
        };
        let container = item(0).CurrentSelectionContainer()?;
        let group = container
            .GetCurrentPatternAs::<IUIAutomationSelectionPattern>(UIA_SelectionPatternId)?;
        assert!(group.CurrentCanSelectMultiple()?.as_bool());
        for i in 0..3 {
            assert_eq!(
                i32::try_from(&row(i).GetCurrentPropertyValue(UIA_PositionInSetPropertyId)?)?,
                i + 1
            );
            assert_eq!(
                i32::try_from(&row(i).GetCurrentPropertyValue(UIA_SizeOfSetPropertyId)?)?,
                COUNT
            );
            row(i)
                .GetCurrentPatternAs::<IUIAutomationScrollItemPattern>(UIA_ScrollItemPatternId)?
                .ScrollIntoView()?;
        }
        let expect = |indices: &[i32]| {
            eventually("the new selection", || {
                (group.GetCurrentSelection().ok()?.Length().ok()? as usize == indices.len()
                    && (0..3).all(|i| {
                        item(i)
                            .CurrentIsSelected()
                            .is_ok_and(|s| s.as_bool() == indices.contains(&i))
                    }))
                .then_some(())
            })
        };
        expect(&[]);
        item(0).Select()?;
        expect(&[0]);
        item(2).AddToSelection()?;
        expect(&[0, 2]);
        item(0).RemoveFromSelection()?;
        expect(&[2]);
        row(1).SetFocus()?;
        eventually("focus on the second file", || {
            row(1)
                .CurrentHasKeyboardFocus()
                .ok()?
                .as_bool()
                .then_some(())
        });
        expect(&[2]);
        let third = row(2);
        third.SetFocus()?;
        eventually("focus on the third file", || {
            third
                .CurrentHasKeyboardFocus()
                .ok()?
                .as_bool()
                .then_some(())
        });
        let viewport = container.CurrentBoundingRectangle()?;
        let center = (viewport.left + viewport.right) / 2;
        let height = (viewport.top + viewport.bottom) / 2;
        let position = LPARAM((height as u16 as isize) << 16 | center as u16 as isize);
        PostMessageW(
            Some(window),
            WM_MOUSEWHEEL,
            WPARAM((-1440i16 as u16 as usize) << 16),
            position,
        )?;
        eventually("the cursor to scroll above the viewport", || {
            (third.CurrentBoundingRectangle().ok()?.bottom <= viewport.top).then_some(())
        });
        assert!(third.CurrentHasKeyboardFocus()?.as_bool());
        assert_eq!(group.GetCurrentSelection()?.Length()?, 1);
        third
            .GetCurrentPatternAs::<IUIAutomationScrollItemPattern>(UIA_ScrollItemPatternId)?
            .ScrollIntoView()?;
        eventually("the same file to scroll back", || {
            let rect = third.CurrentBoundingRectangle().ok()?;
            (rect.top >= viewport.top && rect.bottom <= viewport.bottom).then_some(())
        });
        assert!(item(2).CurrentIsSelected()?.as_bool());
        // In Details, the right arrow advances to a property within the
        // current file. Only that property should report keyboard focus.
        let focus = automation
            .CreatePropertyCondition(UIA_HasKeyboardFocusPropertyId, &VARIANT::from(true))?;
        PostMessageW(Some(window), WM_KEYDOWN, WPARAM(0x27), LPARAM(1))?;
        PostMessageW(
            Some(window),
            WM_KEYUP,
            WPARAM(0x27),
            LPARAM(0xc0000001u32 as isize),
        )?;
        eventually("focus on the modified date", || {
            let cell = third.FindFirst(TreeScope_Descendants, &focus).ok()?;
            (cell.CurrentControlType().ok()? == UIA_TextControlTypeId).then_some(())
        });
        assert!(!third.CurrentHasKeyboardFocus()?.as_bool());
        assert!(item(2).CurrentIsSelected()?.as_bool());
    }
    Ok(())
}
