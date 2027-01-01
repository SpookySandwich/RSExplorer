//! People who aren't signed in while RSExplorer is uninstalled for all users. Windows has their settings in two files
//! of their profile, which an administrator can open meanwhile.
use super::{registration_of, restore_in};
use std::{io, path::Path};
use windows::{
    Win32::{
        Foundation::{ERROR_NOT_ALL_ASSIGNED, GetLastError, HANDLE, LUID},
        Security::{
            AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_BACKUP_NAME,
            SE_PRIVILEGE_ENABLED, SE_RESTORE_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
            TOKEN_QUERY,
        },
        System::{
            Registry::{HKEY_USERS, RegLoadKeyW, RegUnLoadKeyW},
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    },
    core::HSTRING,
};
use winreg::{
    HKLM, HKU, RegKey,
    enums::{KEY_READ, KEY_SET_VALUE},
};

const PROFILES: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList";
const SETTINGS: &str = "NTUSER.DAT";
/// Linked to from `Software\Classes`, but only while the person is signed in.
const CLASSES: &str = r"AppData\Local\Microsoft\Windows\UsrClass.dat";

/// A file with settings, in the registry for as long as this lives. Every key in it has to be closed before.
struct Hive(HSTRING);

impl Hive {
    /// The person can't sign in properly as long as it is open.
    fn open(profile: &Path, file: &str) -> io::Result<Self> {
        let path = profile.join(file);
        // Windows would make a new one.
        if !path.is_file() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let name = HSTRING::from(format!("RSExplorer-{}-{}", std::process::id(), file.len()));
        unsafe { RegLoadKeyW(HKEY_USERS, &name, &HSTRING::from(path.as_path())) }.ok()?;
        Ok(Self(name))
    }

    fn key(&self) -> io::Result<RegKey> {
        HKU.open_subkey_with_flags(self.0.to_os_string(), KEY_READ | KEY_SET_VALUE)
    }
}

impl Drop for Hive {
    fn drop(&mut self) {
        // Something that looks into the registry, such as a virus scanner, can have a key of it open for a moment.
        for _ in 0..50 {
            if unsafe { RegUnLoadKeyW(HKEY_USERS, &self.0) }.is_ok() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        crate::log::line("the settings of somebody signed out stay open until Windows restarts");
    }
}

/// Whether this process may open such files, as an administrator's can.
fn allowed() -> io::Result<bool> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    let mut token = HANDLE::default();
    let access = TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY;
    unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut token) }?;
    let _token = unsafe { OwnedHandle::from_raw_handle(token.0) };
    for name in [SE_BACKUP_NAME, SE_RESTORE_NAME] {
        let mut privilege = LUID::default();
        unsafe { LookupPrivilegeValueW(None, name, &mut privilege) }?;
        let wanted = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: privilege,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        unsafe { AdjustTokenPrivileges(token, false, Some(&wanted), 0, None, None) }?;
        // It succeeds even so.
        if unsafe { GetLastError() } == ERROR_NOT_ALL_ASSIGNED {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Gives the person with this profile their own file manager back, if `program` is theirs.
fn restore(profile: &Path, program: &Path) -> io::Result<()> {
    let settings = Hive::open(profile, SETTINGS)?;
    let root = settings.key()?;
    if registration_of(&root, program)?.is_some() {
        let classes = Hive::open(profile, CLASSES)?;
        restore_in(&root, Some(&classes.key()?))?;
    }
    Ok(())
}

/// What goes wrong here is no reason to keep RSExplorer installed.
pub(super) fn restore_all(program: &Path) {
    if allowed().unwrap_or(false)
        && let Ok(profiles) = HKLM.open_subkey(PROFILES)
    {
        restore_each(&profiles, program);
    }
}

fn restore_each(profiles: &RegKey, program: &Path) {
    let signed_in: Vec<_> = HKU.enum_keys().flatten().collect();
    let people = profiles.enum_keys().flatten().filter(|person| {
        // Those of this PC, of a domain and of Microsoft Entra, not Windows' own services.
        (person.starts_with("S-1-5-21-") || person.starts_with("S-1-12-1-"))
            && !signed_in.contains(person)
    });
    for person in people {
        let folder = profiles
            .open_subkey(&person)
            .ok()
            .and_then(|key| crate::shell::registered_text(&key, "ProfileImagePath"));
        if let Some(folder) = folder
            && let Err(error) = restore(Path::new(&folder), program)
            && error.kind() != io::ErrorKind::NotFound
        {
            crate::log::line(format_args!(
                "the file manager of somebody signed out was not restored: {error}"
            ));
        }
    }
}
