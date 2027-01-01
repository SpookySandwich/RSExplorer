//! The index of file names that RSExplorer keeps for the PC's own NTFS drives. It says which folders can hold what a
//! search looks for. The search reads those folders as it reads any others, so what it finds is what is there now, what
//! the user may see and what File Explorer's rules let through.
//!
//! Where the index can't answer, on a network drive or when its service is not there, all folders are read instead.

use super::{Filters, aqs::Rule};
use crate::shell::{
    commands::archive_types,
    kind::{Kind, Kinds},
};
use rsexplorer_index::{Answer, Folders, Index, Source, Test};
use std::{path::Path, sync::atomic::AtomicBool, time::SystemTime};

/// The index that a search asks. The tests have some of their own.
pub(super) type Names = dyn Source + Sync;

/// With the switch off the pipe is left alone, even if another account is using the service.
pub(super) fn index() -> Option<Index> {
    if !crate::shell::search_service::enabled() {
        return None;
    }
    #[cfg(feature = "comparison")]
    if let Ok(pipe) = std::env::var("RSEXPLORER_COMPARE_INDEX") {
        return Some(Index::at(&pipe));
    }
    Some(Index::default())
}

/// What the index is asked for: all that a search may find, and as little else as the index can tell apart.
pub(super) fn wanted(rule: &Rule<'_>, filters: Filters, now: SystemTime) -> Test {
    let any = Test::anything;
    let found = Test::all(vec![
        rule.wanted(filters.contents),
        filters.kind.map_or_else(any, |kind| of_kinds(kind.mask())),
        filters.size.map_or_else(any, |band| {
            let (least, most) = band.bytes();
            Test::Size(least, most)
        }),
        filters
            .date
            .and_then(|span| {
                let (first, last) = span.days(&super::local_date(now)?);
                // A day begins at another moment in every time zone, and none is a day away.
                Some(Test::Modified(day(first - 1), day(last + 2)))
            })
            .unwrap_or_else(any),
    ]);
    if filters.archives {
        // What is in an archive can match whatever the archive itself is called.
        let archives = archive_types().iter().cloned().collect();
        return Test::any(vec![found, Test::Extension(archives)]);
    }
    found
}

/// When the day begins that is this many days after 1970, in the ticks the index counts in.
fn day(days: i64) -> i64 {
    const FROM_1601: i64 = 134_774;
    const TICKS: i64 = 864_000_000_000;
    (days + FROM_1601).saturating_mul(TICKS)
}

/// What the index can tell of the items of these kinds.
pub(super) fn of_kinds(kinds: Kinds) -> Test {
    let files = kinds.extensions().map_or(Test::File, Test::Extension);
    if kinds.intersects(Kind::Folder.mask()) {
        Test::any(vec![Test::Folder, files])
    } else {
        files
    }
}

/// The folders in `folder` that can hold what is wanted. `None` if only reading all of them can tell.
pub(super) fn folders(
    names: &Names,
    folder: &Path,
    wanted: &Test,
    cancel: &AtomicBool,
) -> Option<Folders> {
    if *wanted == Test::anything() {
        return None;
    }
    let mut folders = Folders::default();
    let mut inside = true;
    let answer = names.search(folder, true, wanted, cancel, &mut |hit| {
        inside &= folders.insert(&hit.path);
    });
    (inside && answer == Answer::Complete).then_some(folders)
}

#[cfg(test)]
mod tests;
