//! The service's log, one line per event, in its data folder.

use std::fs;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// A line-per-event log in the data folder. It names drives, never files.
pub(crate) struct Log {
    pub(super) file: Mutex<Option<fs::File>>,
}

impl Log {
    pub(crate) fn open(path: &Path) -> Log {
        // Start over past 1 MiB, so the log stays bounded.
        let restarted = if fs::metadata(path).is_ok_and(|m| m.len() > 1 << 20) {
            fs::rename(path, path.with_extension("old.log"))
        } else {
            Ok(())
        };
        let opened = fs::OpenOptions::new().create(true).append(true).open(path);
        let (file, unopened) = match opened {
            Ok(file) => (Some(file), None),
            Err(e) => (None, Some(e)),
        };
        let log = Log { file: Mutex::new(file) };
        if let Err(e) = restarted {
            log.line(&format!("couldn't start a new log: {e}"));
        }
        if let Some(e) = unopened {
            log.line(&format!("couldn't open {}: {e}", path.display()));
        }
        log
    }

    pub(crate) fn line(&self, text: &str) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let secs = now.map_or(0, |time| time.as_secs());
        let (days, rest) = (secs / 86_400, secs % 86_400);
        let line = format!(
            "day {days} {:02}:{:02}:{:02} UTC  {text}\n",
            rest / 3600,
            rest / 60 % 60,
            rest % 60
        );
        let mut slot = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        let failed = match slot.as_mut() {
            Some(file) => file.write_all(line.as_bytes()).err(),
            None => None,
        };
        if let Some(e) = failed {
            // The log can't report its own failure to the file, and it has no second channel when there is
            // no console: it says so once here, and stops writing rather than failing silently line by line.
            eprintln!("couldn't write the log, so nothing more is logged: {e}");
            *slot = None;
        }
    }

    /// Runs `work`. If it panics, this logs the panic and returns `None`, so the calling thread can continue.
    pub(crate) fn catch<T>(&self, what: &str, work: impl FnOnce() -> T) -> Option<T> {
        let panic = match catch_unwind(AssertUnwindSafe(work)) {
            Ok(done) => return Some(done),
            Err(panic) => panic,
        };
        let text = panic.downcast_ref::<&str>().copied();
        let text = text.or_else(|| panic.downcast_ref::<String>().map(String::as_str));
        self.line(&format!("{what} panicked: {}", text.unwrap_or("no message")));
        None
    }
}
