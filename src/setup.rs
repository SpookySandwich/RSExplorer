//! What the setup program and its uninstaller ask of RSExplorer, so that they need to know nothing about its
//! windows, its registration with Windows or its search service. Nothing here shows a dialog: setup has its own.
//! The answer is the exit code. tools/package/Setup.iss reads it.
use crate::{default_manager, launch, shell::search_service};
use std::{
    collections::HashSet,
    ffi::OsString,
    io,
    os::windows::{
        ffi::OsStringExt,
        io::{FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    },
    UI::{
        Input::KeyboardAndMouse::IsWindowEnabled,
        WindowsAndMessaging::{
            EnumWindows, GW_OWNER, GetClassNameW, GetWindow, GetWindowThreadProcessId,
            IsWindowVisible, PostMessageW, WM_CLOSE,
        },
    },
};

/// Any error.
const FAILED: i32 = 1;
/// `Close`: something still runs, a copy or a dialog. It goes on, and nothing else was ended.
const BUSY: i32 = 2;
/// `Close`: RSExplorer ran, if only to wait for requests as the default file manager.
const RAN: i32 = 4;
/// `Close`: it had windows.
const HAD_WINDOWS: i32 = 8;
/// `Uninstall`: the search service is still there. The rest is done.
const SERVICE_LEFT: i32 = 2;

/// How long one `Close` waits. Setup asks again for as long as its user wants to.
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Debug, PartialEq)]
pub(crate) enum Step {
    /// Ends the copy of RSExplorer in this folder, whichever version it is. Only one without a window, if `idle`.
    Close { folder: PathBuf, idle: bool },
    /// Updates the search service only for an account that already uses it.
    UpdateService(Option<isize>),
    /// Takes out of Windows what this copy put there, as `--uninstall` does.
    Uninstall(Option<isize>),
}

impl Step {
    pub(crate) fn run(self) -> i32 {
        let ended = match self {
            Self::Close { folder, idle } => close(&folder, PATIENCE, idle),
            Self::UpdateService(window) => search_service::update(window).map(|()| 0),
            Self::Uninstall(window) => {
                default_manager::withdraw().map(|()| match search_service::remove(window) {
                    Ok(true) => 0,
                    Ok(false) => SERVICE_LEFT,
                    Err(error) => {
                        eprintln!("rsexplorer: the search index was not removed: {error}");
                        SERVICE_LEFT
                    }
                })
            }
        };
        ended.unwrap_or_else(|error| {
            eprintln!("rsexplorer: {error}");
            FAILED
        })
    }
}

/// Closes the windows of the program in `folder` as their close buttons do, and has it give up waiting for requests.
/// It then ends by itself, after what was started in it is done. It is never ended from outside.
fn close(folder: &Path, patience: Duration, idle: bool) -> io::Result<i32> {
    let Ok(program) = std::fs::canonicalize(folder.join("RSExplorer.exe")) else {
        return Ok(0);
    };
    let started = Instant::now();
    let mut found = 0;
    let mut asked = HashSet::new();
    loop {
        let processes = running(&program)?;
        if processes.is_empty() {
            return Ok(found);
        }
        found |= RAN;
        let windows = windows_of(&processes);
        if !windows.is_empty() {
            found |= HAD_WINDOWS;
            if idle {
                return Ok(found | BUSY);
            }
        }
        for window in windows {
            // One that is disabled waits for an answer to a dialog of its own, which is not for setup to give.
            if unsafe { IsWindowEnabled(window) }.as_bool() && asked.insert(window.0 as usize) {
                let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }
        }
        // Again each time: a process that was just starting may not have been listening before. With a damaged
        // registration none of them waits.
        if let Err(error) = default_manager::release(&program) {
            eprintln!("rsexplorer: {error}");
        }
        if started.elapsed() >= patience {
            return Ok(found | BUSY);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The other processes that run `program`, a canonical path. That includes the hosts of its previews.
fn running(program: &Path) -> io::Result<Vec<u32>> {
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }?;
    let _snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot.0) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = Vec::new();
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) };
    while more.is_ok() {
        let end = entry.szExeFile.iter().position(|&unit| unit == 0);
        let name = OsString::from_wide(&entry.szExeFile[..end.unwrap_or(entry.szExeFile.len())]);
        if entry.th32ProcessID != std::process::id()
            && program
                .file_name()
                .is_some_and(|own| own.eq_ignore_ascii_case(&name))
            && image(entry.th32ProcessID)
                .and_then(|image| std::fs::canonicalize(image).ok())
                .is_some_and(|image| image == program)
        {
            found.push(entry.th32ProcessID);
        }
        more = unsafe { Process32NextW(snapshot, &mut entry) };
    }
    Ok(found)
}

fn image(process: u32) -> Option<PathBuf> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) }.ok()?;
    let _process = unsafe { OwnedHandle::from_raw_handle(process.0) };
    launch::image(process)
}

/// The browsing windows of these processes, minimized ones too.
fn windows_of(processes: &[u32]) -> Vec<HWND> {
    struct Search<'a> {
        processes: &'a [u32],
        found: Vec<HWND>,
    }
    unsafe extern "system" fn look(window: HWND, search: LPARAM) -> windows::core::BOOL {
        // The search outlives the call that lists the windows.
        let search = unsafe { &mut *(search.0 as *mut Search) };
        let mut process = 0;
        let mut class = [0u16; 32];
        let length = unsafe {
            GetWindowThreadProcessId(window, Some(&mut process));
            GetClassNameW(window, &mut class)
        };
        // GPUI Fast's name for its windows. Windows' own progress and Properties dialogs have others.
        let ours = search.processes.contains(&process)
            && String::from_utf16_lossy(&class[..length.max(0) as usize]) == "GpuiFast::Window";
        if ours
            && unsafe { IsWindowVisible(window) }.as_bool()
            && unsafe { GetWindow(window, GW_OWNER) }.is_err()
        {
            search.found.push(window);
        }
        true.into()
    }
    let mut search = Search {
        processes,
        found: Vec::new(),
    };
    let _ = unsafe { EnumWindows(Some(look), LPARAM(&raw mut search as isize)) };
    search.found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
    };
    use windows::Win32::System::Threading::CREATE_NO_WINDOW;

    #[test]
    fn what_still_runs_is_waited_for_and_never_ended() {
        let folder = std::env::temp_dir().join(format!("rsexplorer-setup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(
            close(&folder, PATIENCE, false).unwrap(),
            0,
            "no program there"
        );

        let program = folder.join("RSExplorer.exe");
        let shell = crate::shell::windows_directory()
            .unwrap()
            .join(r"System32\cmd.exe");
        std::fs::copy(&shell, &program).unwrap();
        assert_eq!(
            close(&folder, PATIENCE, false).unwrap(),
            0,
            "it does not run"
        );

        // Waits for its input, without a window, until the pipe is closed. The same program elsewhere is another's.
        let wait = |program: &Path| {
            Command::new(program)
                .args(["/d", "/c", "pause"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW.0)
                .spawn()
                .unwrap()
        };
        let mut other = wait(&shell);
        let mut own = wait(&program);
        let short = Duration::from_millis(300);
        assert_eq!(close(&folder, short, false).unwrap(), RAN | BUSY);
        assert!(own.try_wait().unwrap().is_none());

        drop(own.stdin.take());
        assert!(matches!(close(&folder, PATIENCE, false).unwrap(), 0 | RAN));
        own.wait().unwrap();
        assert!(other.try_wait().unwrap().is_none());
        drop(other.stdin.take());
        other.wait().unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
