//! Find immutable rows that another view still owns. Only a new directory
//! read decides which files exist and whether a record can be reused.
use crate::listing::{Entry, Previous, SortSpec};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Weak},
};

type Rows = Arc<Vec<Entry>>;
const MIN_ROWS: usize = 256;
const MAX_VIEWS: usize = 64;

struct View {
    root: PathBuf,
    rows: Weak<Vec<Entry>>,
    order: Option<SortSpec>,
}

#[derive(Default)]
pub(super) struct LiveListings(Vec<View>);

impl gpui::Global for LiveListings {}

impl LiveListings {
    pub(super) fn find(&self, path: &Path) -> Option<Previous> {
        // The spelling of the whole path is observable in a record.
        self.0
            .iter()
            .rev()
            .filter(|v| v.root.as_os_str() == path.as_os_str())
            .find_map(|v| {
                Some(Previous {
                    entries: v.rows.upgrade()?,
                    order: v.order,
                })
            })
    }

    pub(super) fn remember(&mut self, path: &Path, rows: &Rows, order: Option<SortSpec>) {
        if rows.len() < MIN_ROWS || !path.is_absolute() || rows[0].sync.is_some() {
            return;
        }
        let weak = Arc::downgrade(rows);
        self.0
            .retain(|prior| prior.rows.strong_count() != 0 && !weak.ptr_eq(&prior.rows));
        if self.0.len() == MAX_VIEWS {
            self.0.remove(0);
        }
        self.0.push(View {
            root: path.to_owned(),
            rows: weak,
            order,
        });
    }
}

/// Grouping, sorting and filtering are per view. Only share the final
/// vector if all the records are the same in precisely the same order.
pub(super) fn share(ordered: Vec<Entry>, existing: Option<Previous>) -> Rows {
    if let Some(Previous { entries: prior, .. }) = existing
        && ordered.len() == prior.len()
        && ordered
            .iter()
            .zip(prior.iter())
            .all(|(a, b)| Arc::ptr_eq(a, b))
    {
        return prior;
    }
    Arc::new(ordered)
}
