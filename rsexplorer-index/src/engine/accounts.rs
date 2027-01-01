//! The accounts that may use the index, and the switch that each of them has.

use std::io;
use std::sync::{Mutex, PoisonError};

/// Who may use the index, and who has switched it off.
pub(crate) struct Accounts {
    allowed: Vec<String>,
    off: Mutex<Vec<String>>,
    /// Keeps `off` for the next start.
    save: fn(&[String]) -> io::Result<()>,
}

impl Accounts {
    pub(crate) fn new(allowed: Vec<String>, off: Vec<String>, save: fn(&[String]) -> io::Result<()>) -> Accounts {
        Accounts {
            allowed,
            off: Mutex::new(off),
            save,
        }
    }

    /// Whether anybody has it on.
    pub(super) fn any_on(&self) -> bool {
        let off = self.off.lock().unwrap_or_else(PoisonError::into_inner);
        self.allowed.iter().any(|user| !contains(&off, user))
    }

    /// Switches the index on or off for `user`.
    ///
    /// # Errors
    ///
    /// `PermissionDenied` when the service wasn't approved for `user`, and any error from keeping the choice, which
    /// then changes nothing.
    pub(crate) fn switch(&self, user: &str, on: bool) -> io::Result<()> {
        if !contains(&self.allowed, user) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut off = self.off.lock().unwrap_or_else(PoisonError::into_inner);
        let mut now = off.clone();
        now.retain(|sid| !sid.eq_ignore_ascii_case(user));
        if !on {
            now.push(user.to_owned());
        }
        (self.save)(&now)?;
        *off = now;
        Ok(())
    }
}

fn contains(accounts: &[String], user: &str) -> bool {
    accounts.iter().any(|sid| sid.eq_ignore_ascii_case(user))
}
