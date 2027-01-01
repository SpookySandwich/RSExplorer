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

    /// No account at all, for an engine that a test runs.
    #[cfg(any(test, fuzzing, feature = "rehearsal"))]
    pub(super) fn none() -> Accounts {
        Accounts::new(Vec::new(), Vec::new(), |_| Ok(()))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_index_is_kept_while_one_account_has_it_on() {
        let accounts = Accounts::new(vec!["S-1-5-A".into(), "S-1-5-B".into()], vec!["S-1-5-b".into()], |_| {
            Ok(())
        });
        assert!(accounts.any_on());
        accounts.switch("S-1-5-a", false).unwrap();
        accounts.switch("S-1-5-A", false).unwrap();
        assert!(!accounts.any_on());
        accounts.switch("S-1-5-B", true).unwrap();
        assert!(accounts.any_on());
        accounts.switch("S-1-5-B", false).unwrap();
        assert!(!accounts.any_on(), "the other's switch is still off");
    }

    #[test]
    fn a_stranger_and_a_choice_that_cannot_be_kept_change_nothing() {
        let accounts = Accounts::new(vec!["S-1-5-A".into()], Vec::new(), |_| Err(io::ErrorKind::Other.into()));
        let stranger = accounts.switch("S-1-5-B", false).unwrap_err();
        assert_eq!(stranger.kind(), io::ErrorKind::PermissionDenied);
        assert!(accounts.switch("S-1-5-A", false).is_err());
        assert!(accounts.any_on());
    }
}
