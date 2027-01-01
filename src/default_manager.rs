//! Opt-in, per-user folder handling. Commit the original values and all routes
//! in one registry transaction. A failed operation cannot leave half a registration.
use crate::locale::{Text, tr, trf};
use crate::shell::windows_error;
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_FILENAME_EXCED_RANGE, ERROR_INVALID_DATA,
};
mod binding;
mod signed_out;
pub(crate) use binding::active;
use std::{
    ffi::{OsStr, OsString},
    io,
    os::windows::ffi::OsStrExt,
    path::Path,
};
use windows::{
    Win32::{
        Foundation::HWND,
        UI::{
            Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify},
            WindowsAndMessaging::{
                IDNO, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MessageBoxW,
            },
        },
    },
    core::HSTRING,
};
use winreg::{
    HKCU, HKU, RegKey,
    enums::{KEY_READ, KEY_SET_VALUE},
    transaction::Transaction,
    types::ToRegValue,
};

const BACKUP: &str = r"Software\RSExplorer\DefaultManagerV1";
// Append new registrations so older backups remain restorable.
const ROUTES: [(&str, &str); 7] = [
    (
        r"Software\Classes\Folder\shell\open\command",
        r#" --shell-open "%1""#,
    ),
    (
        r"Software\Classes\Folder\shell\explore\command",
        r#" --shell-open "%1""#,
    ),
    (
        r"Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command",
        " --win-e",
    ),
    (
        r"Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\open\command",
        " --win-e",
    ),
    (
        r"Software\Classes\Directory\shell\open\command",
        r#" --shell-open "%1""#,
    ),
    (
        r"Software\Classes\Drive\shell\open\command",
        r#" --shell-open "%1""#,
    ),
    (
        r"Software\Classes\Folder\shell\opennewwindow\command",
        r#" --shell-open "%1""#,
    ),
];
const VALUES: [&str; 2] = ["", "DelegateExecute"];

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn command(exe: &OsStr, args: &str) -> OsString {
    let mut text = OsString::from("\"");
    text.push(exe);
    text.push("\"");
    text.push(args);
    text
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const SIGN_IN: &str = " --default-file-manager";
const NAME: &str = "RSExplorer";
/// In the backup, when the key of the sign-in entries is ours to remove.
const NEW_RUN: &str = "NewRun";

/// Whether a sign-in entry starts this very program, and is not another's of the same name.
fn starts(exe: &Path, value: &winreg::RegValue) -> bool {
    *value == command(exe.as_os_str(), SIGN_IN).to_reg_value()
}

/// True if the account had no sign-in entries at all, and so not even the key for them.
fn register_startup(root: &RegKey, tx: &Transaction, exe: &Path) -> io::Result<bool> {
    let launch = command(exe.as_os_str(), SIGN_IN);
    if launch.encode_wide().count() >= 260 {
        return Err(io::Error::other(windows_error(
            ERROR_FILENAME_EXCED_RANGE,
            "The path is too long for a Windows sign-in command",
        )));
    }
    let (run, disposition) = root.create_subkey_transacted(RUN, tx)?;
    if optional(run.get_raw_value(NAME))?.is_some() {
        return Err(io::Error::other(windows_error(
            ERROR_ALREADY_EXISTS,
            "An RSExplorer sign-in entry already exists",
        )));
    }
    run.set_value(NAME, &launch)?;
    Ok(disposition == winreg::enums::REG_CREATED_NEW_KEY)
}

fn remove_startup(root: &RegKey, tx: &Transaction, exe: &Path) -> io::Result<bool> {
    let Some(run) =
        optional(root.open_subkey_transacted_with_flags(RUN, tx, KEY_READ | KEY_SET_VALUE))?
    else {
        return Ok(true);
    };
    let Some(current) = optional(run.get_raw_value(NAME))? else {
        return Ok(true);
    };
    if !starts(exe, &current) {
        return Ok(false);
    }
    run.delete_value(NAME)?;
    Ok(true)
}

fn enabled(root: &RegKey, exe: &Path) -> Option<RegKey> {
    let settings = root.open_subkey(BACKUP).ok()?;
    let installed: OsString = settings.get_value("Application").ok()?;
    if installed != exe.as_os_str() {
        return None;
    }
    let actual = root.open_subkey(RUN).ok()?.get_raw_value(NAME).ok()?;
    starts(exe, &actual).then_some(settings)
}

/// Only the normal, non-elevated instance serving this executable's
/// folder requests can also receive Win+E. A switch alone grants nothing.
fn activate(exe: &Path) -> io::Result<()> {
    if !crate::launch::relay::is_primary() {
        return Err(io::Error::other(tr(Text::DefaultElevated)));
    }
    let settings = enabled(HKCU, exe).ok_or_else(|| {
        io::Error::other(windows_error(
            ERROR_INVALID_DATA,
            "The default file manager registration changed",
        ))
    })?;
    binding::start(exe.to_owned(), settings)
}

pub(crate) fn resume() {
    if let Ok(exe) = std::env::current_exe()
        && enabled(HKCU, &exe).is_some()
    {
        // Folder requests can still work if Windows refuses the binding.
        let _ = activate(&exe);
    }
}

fn register(root: &RegKey, exe: &Path) -> io::Result<()> {
    if !exe.is_absolute() || exe.to_string_lossy().contains(['%', '"']) {
        return Err(io::Error::other(tr(Text::DefaultBadPath)));
    }
    let tx = Transaction::new()?;
    let (backup, disposition) = root.create_subkey_transacted(BACKUP, &tx)?;
    if disposition != winreg::enums::REG_CREATED_NEW_KEY {
        return Err(io::Error::other(windows_error(
            ERROR_ALREADY_EXISTS,
            "An RSExplorer registration already exists. Restore it first",
        )));
    }
    backup.set_value("Application", &exe.as_os_str())?;
    backup.set_value("RouteCount", &(ROUTES.len() as u32))?;
    if register_startup(root, &tx, exe)? {
        backup.set_value(NEW_RUN, &1u32)?;
    }
    for (index, (path, suffix)) in ROUTES.iter().enumerate() {
        // Save the original depth so even the new per-user CLSID is removed on restore.
        let mut layers = 0u32;
        let mut prefix = *path;
        while optional(root.open_subkey_transacted(prefix, &tx))?.is_none() {
            layers += 1;
            let Some((parent, _)) = prefix.rsplit_once('\\') else {
                break;
            };
            prefix = parent;
        }
        backup.set_value(format!("{index}.depth"), &layers)?;
        let (key, _) = root.create_subkey_transacted(path, &tx)?;
        let mut mask = 0u32;
        for (slot, name) in VALUES.iter().enumerate() {
            if let Some(old) = optional(key.get_raw_value(name))? {
                backup.set_raw_value(format!("{index}.{slot}"), &old)?;
                mask |= 1 << slot;
            }
        }
        backup.set_value(format!("{index}.mask"), &mask)?;
        key.set_value("", &command(exe.as_os_str(), suffix))?;
        key.set_value("DelegateExecute", &"")?;
    }
    drop(backup);
    tx.commit()
}

/// Restore only routes RSExplorer still owns. A subsequent choice made by another file
/// manager takes precedence, including when just its DelegateExecute has changed.
fn restore(root: &RegKey) -> io::Result<usize> {
    restore_in(root, None)
}

/// `classes` is what `Software\Classes` leads to, where `root` doesn't have it.
fn restore_in(root: &RegKey, classes: Option<&RegKey>) -> io::Result<usize> {
    let at = |path: &'static str| match (classes, path.strip_prefix(r"Software\Classes\")) {
        (Some(classes), Some(rest)) => (classes, rest),
        _ => (root, path),
    };
    let tx = Transaction::new()?;
    let backup = root.open_subkey_transacted(BACKUP, &tx)?;
    let exe: OsString = backup.get_value("Application")?;
    let count = backup.get_value::<u32, _>("RouteCount")?;
    if count as usize != ROUTES.len() {
        return Err(io::Error::other(windows_error(
            ERROR_INVALID_DATA,
            "The registration is damaged or belongs to another RSExplorer version",
        )));
    }
    let mut skipped = 0;
    for (index, (path, suffix)) in ROUTES.iter().enumerate().rev() {
        let layers: u32 = backup.get_value(format!("{index}.depth"))?;
        let mask: u32 = backup.get_value(format!("{index}.mask"))?;
        if mask >= (1 << VALUES.len()) || layers as usize > path.split('\\').count() {
            return Err(io::Error::other(windows_error(
                ERROR_INVALID_DATA,
                "Incomplete registration backup",
            )));
        }
        let (hive, place) = at(path);
        let Some(key) = optional(hive.open_subkey_transacted_with_flags(
            place,
            &tx,
            winreg::enums::KEY_READ | winreg::enums::KEY_SET_VALUE,
        ))?
        else {
            skipped += 1;
            continue;
        };
        let expected = command(&exe, suffix);
        if optional(key.get_raw_value(""))?.as_ref() != Some(&expected.to_reg_value())
            || optional(key.get_raw_value("DelegateExecute"))?.as_ref() != Some(&"".to_reg_value())
        {
            skipped += 1;
            continue;
        }
        for (slot, name) in VALUES.iter().enumerate() {
            if mask & (1 << slot) == 0 {
                key.delete_value(name)?;
            } else {
                let saved = backup.get_raw_value(format!("{index}.{slot}"))?;
                key.set_raw_value(name, &saved)?;
            }
        }
        drop(key);
        let mut prefix = *path;
        for _ in 0..layers {
            if prefix == r"Software\Classes" || prefix == "Software" {
                break;
            }
            let (hive, place) = at(prefix);
            let info = hive.open_subkey_transacted(place, &tx)?.query_info()?;
            if info.sub_keys != 0 || info.values != 0 {
                break;
            }
            hive.delete_subkey_transacted(place, &tx)?;
            let Some((parent, _)) = prefix.rsplit_once('\\') else {
                break;
            };
            prefix = parent;
        }
    }
    if !remove_startup(root, &tx, Path::new(&exe))? {
        skipped += 1;
    }
    if optional(backup.get_value::<u32, _>(NEW_RUN))?.is_some()
        && let Some(run) = optional(root.open_subkey_transacted(RUN, &tx))?
    {
        let info = run.query_info()?;
        drop(run);
        if info.sub_keys == 0 && info.values == 0 {
            root.delete_subkey_transacted(RUN, &tx)?;
        }
    }
    drop(backup);
    root.delete_subkey_transacted(BACKUP, &tx)?;
    tx.commit()?;
    Ok(skipped)
}

/// The registration, if it is that of `program` and not of another copy of RSExplorer.
fn registration_of(root: &RegKey, program: &Path) -> io::Result<Option<RegKey>> {
    let settings = optional(root.open_subkey_with_flags(BACKUP, KEY_READ | KEY_SET_VALUE))?;
    let Some(settings) = settings else {
        return Ok(None);
    };
    let registered: OsString = settings.get_value("Application")?;
    let file = |path: &Path| std::fs::canonicalize(path).ok();
    let same = file(Path::new(&registered)).is_some_and(|other| Some(other) == file(program));
    Ok(same.then_some(settings))
}

/// Has a process of `program` that waits as the default file manager give up Win+E and end with its last window. It
/// stops at any change to these settings, as when they are removed. Everything stays registered, so the next process
/// goes on.
fn let_go(root: &RegKey, program: &Path) -> io::Result<()> {
    if let Some(settings) = registration_of(root, program)? {
        // Windows takes no notice of a value that is written again as it was.
        settings.set_value("Closing", &1u32)?;
        settings.delete_value("Closing")?;
    }
    Ok(())
}

/// The settings of everybody signed in to this PC that this process may change. Without an administrator's rights
/// those are the user's own.
fn accounts() -> impl Iterator<Item = RegKey> {
    HKU.enum_keys()
        .flatten()
        .filter(|account| !account.ends_with("_Classes"))
        .filter_map(|account| {
            HKU.open_subkey_with_flags(account, KEY_READ | KEY_SET_VALUE)
                .ok()
        })
}

pub(crate) fn release(program: &Path) -> io::Result<()> {
    accounts().try_for_each(|account| let_go(&account, program))
}

/// Restores the previous file manager without a question, for the uninstaller, which has asked. The registration of
/// another copy of RSExplorer is left alone.
pub(crate) fn withdraw() -> io::Result<()> {
    let program = std::env::current_exe()?;
    for account in accounts() {
        if registration_of(&account, &program)?.is_none() {
            continue;
        }
        crate::shell::capture::allow_operation("Change default file manager")
            .map_err(io::Error::other)?;
        restore(&account)?;
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    }
    signed_out::restore_all(&program);
    Ok(())
}

pub(crate) fn registered() -> io::Result<bool> {
    Ok(optional(HKCU.open_subkey(BACKUP))?.is_some())
}

/// Returning false includes Escape, the close button, and the default No.
fn confirm(owner: Option<HWND>, restoring: bool) -> io::Result<bool> {
    use windows::{
        Win32::UI::Controls::{
            TASKDIALOGCONFIG, TDCBF_NO_BUTTON, TDCBF_YES_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION,
            TDF_POSITION_RELATIVE_TO_WINDOW, TaskDialogIndirect,
        },
        core::PCWSTR,
    };
    let caption = HSTRING::from(tr(Text::DefaultTitle));
    let title = HSTRING::from(tr(if restoring {
        Text::DefaultRestoreAsk
    } else {
        Text::DefaultUseAsk
    }));
    let body = HSTRING::from(tr(if restoring {
        Text::DefaultRestoreText
    } else {
        Text::DefaultUseText
    }));
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: owner.unwrap_or_default(),
        pszWindowTitle: PCWSTR(caption.as_ptr()),
        pszMainInstruction: PCWSTR(title.as_ptr()),
        pszContent: PCWSTR(body.as_ptr()),
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW,
        dwCommonButtons: TDCBF_YES_BUTTON | TDCBF_NO_BUTTON,
        nDefaultButton: IDNO.0,
        ..Default::default()
    };
    let mut answer = IDNO.0;
    unsafe { TaskDialogIndirect(&config, Some(&mut answer), None, None) }
        .map_err(io::Error::other)?;
    Ok(answer == IDYES.0)
}

fn prompt(owner: Option<HWND>, restore_only: bool) -> io::Result<bool> {
    let registered = registered()?;
    let exe = std::env::current_exe()?;
    let title = &HSTRING::from(tr(Text::DefaultTitle));
    if !registered && restore_only {
        unsafe {
            MessageBoxW(
                owner,
                &HSTRING::from(tr(Text::DefaultNothing)),
                title,
                MB_OK | MB_ICONINFORMATION,
            )
        };
        return Ok(false);
    }
    if !confirm(owner, registered)? {
        return Ok(false);
    }
    crate::shell::capture::allow_operation("Change default file manager")
        .map_err(io::Error::other)?;
    let skipped = if registered {
        restore(HKCU)?
    } else {
        if !crate::launch::relay::is_primary() {
            return Err(io::Error::other(tr(Text::DefaultElevated)));
        }
        register(HKCU, &exe)?;
        if let Err(error) = activate(&exe) {
            restore(HKCU)?;
            return Err(io::Error::other(trf(Text::DefaultFailed, &[&error])));
        }
        0
    };
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    if skipped != 0 {
        unsafe {
            MessageBoxW(
                owner,
                &HSTRING::from(tr(Text::DefaultSkipped)),
                title,
                MB_OK | MB_ICONINFORMATION,
            )
        };
    }
    Ok(true)
}

pub(crate) fn configure(owner: Option<HWND>) -> Result<(), String> {
    match prompt(owner, false) {
        Ok(true) => Ok(()),
        Ok(false) => Err(String::new()),
        Err(error) => Err(error.to_string()),
    }
}

fn show_error(error: &io::Error, title: &str) {
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(error.to_string()),
            &HSTRING::from(title),
            MB_OK | MB_ICONERROR,
        )
    };
}

pub(crate) fn restore_from_command_line() -> io::Result<()> {
    prompt(None, true)
        .map(drop)
        .inspect_err(|error| show_error(error, tr(Text::DefaultRestoreFailed)))
}

/// Takes out of Windows what RSExplorer put there, so that its folder can be deleted: that it is the
/// default file manager, and the service of its search. Whoever refuses one of them keeps the rest.
pub(crate) fn uninstall() -> io::Result<()> {
    if registered()?
        && !prompt(None, true)
            .inspect_err(|error| show_error(error, tr(Text::DefaultRestoreFailed)))?
    {
        return Ok(());
    }
    crate::shell::search_service::remove(None)
        .map(drop)
        .inspect_err(|error| show_error(error, "RSExplorer"))
}
