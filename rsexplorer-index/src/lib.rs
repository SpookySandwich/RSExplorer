//! Filename search for whole NTFS drives. A service reads each drive's Master File Table once, keeps every name with
//! its rough size and date in memory, follows the drive's change journal to stay current, and answers the
//! program over a named pipe. Only the users it was installed for, and administrators, can open the pipe.
//!
//! The program takes this crate without its `service` feature and gets the client alone: [`Index`], [`install`] and
//! [`uninstall`].
//!
//! Cut down from glint's index, Copyright (c) 2025-2026 Shadi Sadi, MIT (`LICENSE-glint.txt`). README.md says what was
//! kept, what was left out and what was changed.
//!
//! Modules that parse data from a drive or a saved index deny `clippy::indexing_slicing` and read with `get` and the
//! helpers in `le`. Unsafe code is limited to `win` and its modules, and to the pipe, the installer and the service's
//! dispatcher, which call Windows themselves.

#![warn(missing_docs)]

mod client;
mod fold;
mod le;
mod names;
mod num;
mod proto;
mod wanted;
mod win;
#[cfg_attr(not(feature = "service"), expect(dead_code, reason = "the client only reads names"))]
mod wtf8;

#[cfg(feature = "service")]
mod cli;
#[cfg(feature = "service")]
mod engine;
/// The entry points that the fuzz targets in `fuzz/` run.
#[cfg(any(all(test, feature = "service"), fuzzing))]
pub mod fuzzing;
#[cfg(feature = "service")]
mod install;
#[cfg(feature = "service")]
mod pipe;
#[cfg(feature = "service")]
mod query;
#[cfg(feature = "service")]
mod record;
/// A made-up drive to rehearse with.
#[cfg(feature = "rehearsal")]
pub mod rehearsal;
#[cfg(feature = "service")]
mod rough;
#[cfg(feature = "service")]
mod service;
#[cfg(feature = "service")]
mod snapshot;
#[cfg(feature = "service")]
mod tree;
#[cfg(feature = "service")]
mod usn;
#[cfg(feature = "service")]
mod volume;

#[cfg(feature = "service")]
pub use cli::run;
pub use client::{Answer, Folders, Index, Source, install, installed, uninstall};
pub use proto::{DriveState, DriveStatus, Hit, Status};
pub use wanted::Test;

/// The version of this crate. The program installs its service again when another version runs.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Removes a file or folder that a test made, with everything in it, if it is there. A test calls this before it
/// starts, for what an earlier run left, and when it ends. What can't be removed, as when something still has it
/// open, stays in the temp folder and changes no test's result.
#[cfg(all(test, feature = "service"))]
pub(crate) fn remove_test_files(path: &std::path::Path) {
    let _ = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
}
