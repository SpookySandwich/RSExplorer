//! The service that keeps the index of file names, as a part of the program. Windows asks for approval once to install
//! it. Without it every search reads the folders instead, so nothing here is worth a message of its own.

use super::{Apartment, capture};
use std::{
    io,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};
use windows::Win32::Foundation::ERROR_CANCELLED;

/// Its executable, which lies beside this one. A build without it has no service to offer.
fn executable() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let service = exe.with_file_name("rsexplorer-index.exe");
    service.is_file().then_some(service)
}

/// Whether one version of the service is older than another.
fn older(version: &str, than: &str) -> bool {
    let numbers = |text: &str| -> Vec<u32> {
        text.split('.')
            .map(|part| part.parse().unwrap_or(0))
            .collect()
    };
    numbers(version) < numbers(than)
}

/// Whether Windows has no service of ours, an older one than this program brings, or one that only knows other users
/// of this PC.
fn missing() -> bool {
    !rsexplorer_index::installed()
        || match rsexplorer_index::Index::default().status() {
            Ok(running) => older(&running.version, rsexplorer_index::VERSION),
            Err(error) => error.kind() == io::ErrorKind::PermissionDenied,
        }
}

/// Whether Windows has asked the user in the life of this process, or setup has just before it.
static ASKED: AtomicBool = AtomicBool::new(false);

pub(crate) fn asked() {
    ASKED.store(true, Ordering::Relaxed);
}

/// Has Windows ask for approval over the window `owner` if the service is to be installed. That is once at most in the
/// life of this process: whoever refuses is asked again the next time they start the program, and not before.
pub(crate) fn offer(owner: Option<isize>) {
    if capture::active() || capture::made_up() || ASKED.swap(true, Ordering::Relaxed) {
        return;
    }
    if executable().is_none() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("rsexplorer-search-service".into())
        .spawn(move || {
            if let Err(error) = install(owner) {
                eprintln!("rsexplorer: the search index was not installed: {error}");
            }
        });
}

/// Installs the service if it is missing, and waits until it runs. Windows asks for approval over `owner`.
pub(crate) fn install(owner: Option<isize>) -> io::Result<()> {
    let service = executable().ok_or(io::ErrorKind::NotFound)?;
    if !missing() {
        return Ok(());
    }
    let _apartment = Apartment::ole();
    rsexplorer_index::install(&service, owner)
}

/// Removes the service with its index, if there is one. False if the approval was refused.
pub(crate) fn remove(owner: Option<isize>) -> io::Result<bool> {
    if !rsexplorer_index::installed() {
        return Ok(true);
    }
    capture::allow_operation("Remove the search index").map_err(io::Error::other)?;
    let service = executable().ok_or(io::ErrorKind::NotFound)?;
    let _apartment = Apartment::ole().map_err(io::Error::other)?;
    match rsexplorer_index::uninstall(&service, owner) {
        Err(error) if error.raw_os_error() == Some(ERROR_CANCELLED.0.cast_signed()) => Ok(false),
        removed => removed.map(|()| true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_older_service_is_replaced() {
        assert!(older("0.1.0", "0.1.1"));
        assert!(older("0.9.0", "0.10.0"));
        assert!(!older("0.1.0", "0.1.0"));
        assert!(
            !older("1.0.0", "0.9.9"),
            "an older program leaves a newer service alone"
        );
    }

    #[test]
    fn a_build_without_the_service_beside_it_never_asks() {
        // The tests run from a folder of their own.
        assert!(executable().is_none());
        offer(None);
    }
}
