//! What the service's registry key says of its accounts and its version. Both the client and the service read it.

#![forbid(unsafe_code)]

use super::os_error;
use crate::names;
use std::io;
use windows_registry::{LOCAL_MACHINE, Type, Value};

/// A value of the service's key. `None` when the value or the key isn't there.
///
/// # Errors
///
/// When Windows refuses access.
fn value(name: &str) -> io::Result<Option<Value>> {
    match LOCAL_MACHINE
        .open(names::PARAMETERS)
        .and_then(|key| key.get_value(name))
        .map_err(os_error)
    {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        other => other.map(Some),
    }
}

/// A list of accounts, empty when there is none.
///
/// # Errors
///
/// When Windows refuses access or the list is corrupt.
fn accounts(name: &str) -> io::Result<Vec<String>> {
    match value(name)? {
        None => Ok(Vec::new()),
        Some(value) if value.ty() == Type::MultiString => Ok(value
            .as_wide()
            .split(|&unit| unit == 0)
            .filter(|sid| !sid.is_empty())
            .map(String::from_utf16_lossy)
            .collect()),
        Some(_) => Err(io::ErrorKind::InvalidData.into()),
    }
}

/// The accounts the service was approved for.
///
/// # Errors
///
/// As `accounts`.
pub(crate) fn allowed_users() -> io::Result<Vec<String>> {
    accounts(names::ALLOWED_USERS)
}

/// Those that have switched the index off.
///
/// # Errors
///
/// As `accounts`.
pub(crate) fn switched_off() -> io::Result<Vec<String>> {
    accounts(names::SWITCHED_OFF)
}

/// The version of the installed service, empty for one that didn't record it.
///
/// # Errors
///
/// When Windows refuses access or the value isn't text.
pub(crate) fn installed_version() -> io::Result<String> {
    value(names::INSTALLED_VERSION)?.map_or_else(|| Ok(String::new()), |value| value.try_into().map_err(os_error))
}
