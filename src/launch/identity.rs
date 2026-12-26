//! Identity and handle checks for local activation. The pipe name separates
//! desktops, Windows logons and app copies. Both ends independently check the
//! kernel's process ID before exchanging a folder path. No elevated listener.
use std::{
    ffi::OsString,
    hash::{DefaultHasher, Hash, Hasher},
    os::windows::{
        ffi::OsStringExt,
        io::{FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
};
use windows::{
    Win32::{
        Foundation::HANDLE,
        Security::{
            GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_STATISTICS, TokenElevation,
            TokenStatistics,
        },
        System::{
            StationsAndDesktops::{GetThreadDesktop, GetUserObjectInformationW, UOI_NAME},
            Threading::{
                GetCurrentProcess, GetCurrentThreadId, OpenProcess, OpenProcessToken,
                PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
            },
        },
    },
    core::{HSTRING, PWSTR},
};

#[derive(PartialEq, Eq, Hash)]
pub(super) struct Identity {
    image: PathBuf,
    logon: (i32, u32),
}

/// The file that a process runs.
pub(crate) fn image(process: HANDLE) -> Option<PathBuf> {
    let mut path = vec![0u16; 32768];
    let mut length = path.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut length,
        )
    }
    .ok()?;
    Some(OsString::from_wide(&path[..length as usize]).into())
}

impl Identity {
    fn read(process: HANDLE) -> Option<Self> {
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
            let _token = OwnedHandle::from_raw_handle(token.0);
            let mut elevation = TOKEN_ELEVATION::default();
            let mut bytes = 0;
            GetTokenInformation(
                token,
                TokenElevation,
                Some((&raw mut elevation).cast()),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut bytes,
            )
            .ok()?;
            if elevation.TokenIsElevated != 0 {
                return None;
            }
            let mut stats = TOKEN_STATISTICS::default();
            GetTokenInformation(
                token,
                TokenStatistics,
                Some((&raw mut stats).cast()),
                size_of::<TOKEN_STATISTICS>() as u32,
                &mut bytes,
            )
            .ok()?;
            let auth = stats.AuthenticationId;
            Some(Self {
                image: image(process)?,
                logon: (auth.HighPart, auth.LowPart),
            })
        }
    }

    pub(super) fn local() -> Option<(Self, HSTRING)> {
        let identity = Self::read(unsafe { GetCurrentProcess() })?;
        let mut name = [0u16; 512];
        let mut used = 0;
        unsafe {
            let desktop = GetThreadDesktop(GetCurrentThreadId()).ok()?;
            GetUserObjectInformationW(
                HANDLE(desktop.0),
                UOI_NAME,
                Some(name.as_mut_ptr().cast()),
                size_of_val(&name) as u32,
                Some(&mut used),
            )
            .ok()?;
        }
        let mut hash = DefaultHasher::new();
        identity.hash(&mut hash);
        name.get(..used as usize / 2)?.hash(&mut hash);
        let pipe = HSTRING::from(format!(
            r"\\.\pipe\RSExplorer.Browse.1.{:016x}",
            hash.finish()
        ));
        Some((identity, pipe))
    }

    pub(super) fn peer(&self, pid: u32) -> Option<OwnedHandle> {
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
        let owned = unsafe { OwnedHandle::from_raw_handle(process.0) };
        (Self::read(process)? == *self).then_some(owned)
    }
}
