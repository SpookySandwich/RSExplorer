//! Searching a tree by name, size and date, in parallel.

use super::{IdMap, MAX_DEPTH, NONE, Named, REACHED_KEPT, ROOT, Rec, Search, Tree, position};
use crate::query::Item;
use rayon::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// How many records one task of a search looks at.
const CHUNK: usize = 1 << 12;
/// How many records a scan looks at between asking whether anyone still waits for it: one name can be slow to
/// match, and a chunk is thousands of them.
const GONE_EVERY: u32 = 256;

/// Part of a search's matches.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Found {
    /// The names that match, record by record.
    pub names: Vec<Named>,
    /// The record that the search goes on from, or `None` when it has looked at all of them.
    pub next: Option<u32>,
}

/// State a name scan carries from one name to the next, so siblings share their folder's work.
struct FolderScan {
    last: u32,
    last_is_below: bool,
    /// Whether each folder holding matches is below the searched one.
    reached: IdMap<bool>,
    /// Room for `Matcher::accepts` to work in.
    scratch: String,
}

impl FolderScan {
    fn new() -> FolderScan {
        FolderScan {
            last: NONE,
            last_is_below: false,
            reached: IdMap::default(),
            scratch: String::new(),
        }
    }

    /// Whether what is in the folder `parent` is in the search.
    fn reachable(&mut self, tree: &Tree, parent: u32, search: &Search<'_>) -> bool {
        if !search.deep || parent == search.scope {
            return parent == search.scope;
        }
        if parent != self.last {
            self.last_is_below = if let Some(&known) = self.reached.get(&parent) {
                known
            } else {
                let known = tree.reachable(parent, search.scope);
                if self.reached.len() >= REACHED_KEPT {
                    self.reached.clear();
                }
                self.reached.insert(parent, known);
                known
            };
            self.last = parent;
        }
        self.last_is_below
    }
}

impl Tree {
    /// The names that match, from record `from` on. The scan ends once more than `enough` names match: what it
    /// answers is then the start of the rest, and says where the rest goes on.
    ///
    /// Abandoned once `gone` reports that nobody waits for the answer, for example after a newer key press. A chunk
    /// of names asks `gone` every few hundred of them, so a scan of millions of names ends within one name's time of
    /// a few hundred. The partial result is incomplete and must be discarded.
    pub(crate) fn search(
        &self,
        search: &Search<'_>,
        from: u32,
        enough: usize,
        gone: &(dyn Fn() -> bool + Sync),
    ) -> Found {
        let from = from as usize;
        let matched = AtomicUsize::new(0);
        // `par_bridge` takes the chunks in index order, so the ones it never took come after all the others.
        let mut chunks: Vec<(usize, Vec<Named>)> = self
            .recs
            .get(from..)
            .unwrap_or_default()
            .chunks(CHUNK)
            .enumerate()
            .take_while(|_| matched.load(Ordering::Relaxed) <= enough)
            .par_bridge()
            .map_init(FolderScan::new, |folders, (chunk, recs)| {
                let mut found = Vec::new();
                self.scan_chunk(search, gone, position(from + chunk * CHUNK), recs, folders, &mut found);
                matched.fetch_add(found.len(), Ordering::Relaxed);
                (chunk, found)
            })
            .collect();
        chunks.sort_unstable_by_key(|&(chunk, _)| chunk);
        let next = from + chunks.len() * CHUNK;
        let mut names = Vec::with_capacity(matched.into_inner());
        for (_, found) in chunks {
            names.extend(found);
        }
        Found {
            names,
            next: (next < self.recs.len()).then(|| position(next)),
        }
    }

    /// Adds to `found` the matches among `recs`, which start at record `first`. `folders` is kept from one chunk to the
    /// next.
    fn scan_chunk(
        &self,
        search: &Search<'_>,
        gone: &(dyn Fn() -> bool + Sync),
        first: u32,
        recs: &[Rec],
        folders: &mut FolderScan,
        found: &mut Vec<Named>,
    ) {
        let mut further = self.further_of(first, position(first as usize + recs.len())).peekable();
        for (n, rec) in (first..).zip(recs) {
            if (n - first).is_multiple_of(GONE_EVERY) && gone() {
                return;
            }
            if !rec.named() {
                continue;
            }
            let mut look = |named: Named| {
                let item = Item {
                    name: self.names.get(named.name),
                    dir: rec.dir(),
                    size: rec.size,
                    day: rec.day,
                    unsure: rec.unsure(),
                };
                if search.matcher.accepts(&item, &mut folders.scratch) && folders.reachable(self, named.parent, search)
                {
                    found.push(named);
                }
            };
            look(Named {
                rec: n,
                parent: rec.parent,
                name: rec.name,
            });
            while let Some(more) = further.next_if(|more| more.rec == n) {
                look(*more);
            }
        }
    }

    /// Whether folder `dir` is `scope` or below it.
    fn reachable(&self, mut dir: u32, scope: u32) -> bool {
        for _ in 0..MAX_DEPTH {
            if dir == scope {
                return true;
            }
            if dir == ROOT {
                return false;
            }
            let Some(rec) = self.rec(dir).filter(|rec| rec.named()) else {
                return false;
            };
            dir = rec.parent;
        }
        false
    }
}
