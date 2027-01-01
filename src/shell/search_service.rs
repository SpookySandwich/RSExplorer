//! Fast search is optional. Windows asks an administrator once, to install its service. From then on
//! the account has a switch for it, which the service keeps, shared by every window and process.
use super::{Apartment, capture};
use rsexplorer_index::{Index, VERSION, older};
use std::{io, path::PathBuf};
use windows::Win32::Foundation::ERROR_CANCELLED;

/// Its executable, which lies beside this one. A build without it has no service to offer.
fn executable() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let service = exe.with_file_name("rsexplorer-index.exe");
    service.is_file().then_some(service)
}

// The comparison binary can exercise the real controls against its private index without ever asking for elevation.
#[cfg(feature = "comparison")]
fn simulated() -> Option<std::sync::MutexGuard<'static, Option<bool>>> {
    use std::sync::{Mutex, PoisonError};
    static STATE: Mutex<Option<bool>> = Mutex::new(None);
    (capture::active() && std::env::var_os("RSEXPLORER_COMPARE_INDEX").is_some())
        .then(|| STATE.lock().unwrap_or_else(PoisonError::into_inner))
}

pub(crate) fn available() -> bool {
    #[cfg(feature = "comparison")]
    if simulated().is_some() {
        return true;
    }
    executable().is_some()
}

/// Whether this account has Fast search on. `None` without the service this version came with.
pub(crate) fn state() -> io::Result<Option<bool>> {
    #[cfg(feature = "comparison")]
    if let Some(state) = simulated() {
        return Ok(*state);
    }
    let service = rsexplorer_index::registration()?;
    Ok(service
        .filter(|now| !older(&now.version, VERSION))
        .map(|now| now.on))
}

pub(crate) fn enabled() -> bool {
    state().is_ok_and(|on| on == Some(true))
}

/// The only way to a prompt. Whoever declines it changes nothing, and is told nothing.
fn ask(
    action: fn(&std::path::Path, Option<isize>) -> io::Result<()>,
    owner: Option<isize>,
) -> io::Result<bool> {
    capture::allow_operation("Change Fast search").map_err(io::Error::other)?;
    let service = executable().ok_or(io::ErrorKind::NotFound)?;
    let _apartment = Apartment::ole().map_err(io::Error::other)?;
    match action(&service, owner) {
        Err(error) if error.raw_os_error() == Some(ERROR_CANCELLED.0.cast_signed()) => Ok(false),
        result => result.map(|()| true),
    }
}

/// Installs the service for this account. Runs on the settings worker.
pub(crate) fn approve(owner: Option<isize>) -> Result<(), String> {
    #[cfg(feature = "comparison")]
    if let Some(mut state) = simulated() {
        *state = Some(true);
        return Ok(());
    }
    let approved =
        ask(rsexplorer_index::install, owner).map_err(|error| super::io_message(&error))?;
    // The account may have switched off an older service, and a newer one keeps to that.
    if approved && !enabled() {
        switch(true)?;
    }
    Ok(())
}

/// Setup brings the service of an account that uses it up to date with the program.
pub(crate) fn update(owner: Option<isize>) -> io::Result<()> {
    if older_than(VERSION) {
        ask(rsexplorer_index::install, owner)?;
    }
    Ok(())
}

/// Whether this account uses a service that is older than `version`.
pub(crate) fn older_than(version: &str) -> bool {
    rsexplorer_index::registration()
        .is_ok_and(|now| now.is_some_and(|now| older(&now.version, version)))
}

/// Turns the switch, for which Windows doesn't ask.
pub(crate) fn switch(on: bool) -> Result<(), String> {
    #[cfg(feature = "comparison")]
    if let Some(mut state) = simulated() {
        *state = Some(on);
        return Ok(());
    }
    capture::allow_operation("Switch Fast search")?;
    Index::default()
        .switch(on)
        .map_err(|error| super::io_message(&error))
}

/// Uninstall leaves another account's index alone. False means the user declined.
pub(crate) fn remove(owner: Option<isize>) -> io::Result<bool> {
    if rsexplorer_index::registration()?.is_some() {
        ask(rsexplorer_index::uninstall, owner)
    } else {
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_without_the_service_beside_it_never_asks() {
        // The tests run from a folder of their own.
        assert!(!available());
    }
}
