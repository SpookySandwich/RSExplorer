//! Per-tab travel history. A visit holds a location and the information needed to
//! reconstruct a search. Entries, page entities and watchers belong to the live tab.
use super::position::{Bookmark, Position};
use super::{Columns, FolderView, RSExplorer, SortSpec, groups, results, same_path, search};
use crate::listing::roots::Root;
use gpui::{App, Context, Window};
use std::path::{Path, PathBuf};

const LIMIT: usize = 128;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Navigation {
    Initial,
    Visit,
    Tree,
    /// A direct submission in this window's address field. Only that
    /// explicit gesture can fall back to opening a file association.
    Address(Option<isize>),
    Back(usize),
    Forward(usize),
    Refresh,
    Sort,
    Search,
    SearchSort,
}

impl Navigation {
    pub(super) fn is_search(self) -> bool {
        matches!(self, Self::Search | Self::SearchSort)
    }

    pub(super) fn user(self) -> bool {
        self.visit() || matches!(self, Self::Back(_) | Self::Forward(_))
    }

    pub(super) fn visit(self) -> bool {
        matches!(self, Self::Visit | Self::Tree | Self::Address(_))
    }
}

pub(super) struct SavedSearch {
    pub query: String,
    pub template: Option<std::sync::Arc<results::Template>>,
    pub picked: bool,
    pub view: FolderView,
    pub filters: search::Filters,
    pub sort: SortSpec,
    pub group: Option<SortSpec>,
    pub columns: Columns,
    pub column_filters: groups::Filters,
}

enum View {
    Rows(Position),
    Page(Box<crate::page::history::Snapshot>),
}

pub(super) struct Visit {
    view: View,
    pub(super) folder_filters: groups::Filters,
    path: PathBuf,
    root: Option<Root>,
    search: Option<Box<SavedSearch>>,
}

/// A place in the lists of Back and Forward.
pub(crate) struct Stop<'a> {
    pub path: &'a Path,
    pub root: Option<&'a Root>,
    pub query: Option<&'a str>,
}

#[derive(Default)]
pub(super) struct Journal {
    back: Vec<Visit>,
    forward: Vec<Visit>,
}

impl Journal {
    fn destination(&self, direction: Navigation, path: &Path) -> Option<&Visit> {
        match direction {
            Navigation::Back(steps) => self.target(true, steps),
            Navigation::Forward(steps) => self.target(false, steps),
            _ => None,
        }
        .filter(|visit| same_path(&visit.path, path))
    }

    pub(super) fn folder_filters(&self, direction: Navigation, path: &Path) -> groups::Filters {
        self.destination(direction, path)
            .map(|v| v.folder_filters.clone())
            .unwrap_or_default()
    }

    /// Where the trail began at the visit a step goes to.
    pub(super) fn root(&self, direction: Navigation, path: &Path) -> Option<Root> {
        self.destination(direction, path)?.root.clone()
    }

    pub(super) fn folder_top(&self, direction: Navigation, path: &Path) -> f32 {
        match self.destination(direction, path).map(|v| &v.view) {
            Some(View::Rows(position)) => -f32::from(position.offset.y),
            _ => 0.,
        }
    }

    fn entries(&self, back: bool) -> &[Visit] {
        if back { &self.back } else { &self.forward }
    }

    fn target(&self, back: bool, steps: usize) -> Option<&Visit> {
        let entries = self.entries(back);
        entries.get(entries.len().checked_sub(steps)?)
    }

    // Only called when the destination is ready. Multiple steps must leave
    // both stacks in exactly the order obtained by taking single steps.
    fn commit(&mut self, direction: Navigation, previous: Visit) -> Option<Visit> {
        let (from, to, steps) = match direction {
            Navigation::Visit | Navigation::Tree | Navigation::Address(_) => {
                self.forward.clear();
                if self.back.len() == LIMIT {
                    self.back.remove(0);
                }
                self.back.push(previous);
                return None;
            }
            Navigation::Back(n) => (&mut self.back, &mut self.forward, n),
            Navigation::Forward(n) => (&mut self.forward, &mut self.back, n),
            _ => return None,
        };
        if steps == 0 || steps > from.len() {
            return None;
        }
        to.push(previous);
        let skipped = from.len() - steps + 1;
        to.extend(from.drain(skipped..).rev());
        from.pop()
    }
}

impl RSExplorer {
    pub(crate) fn can_back(&self) -> bool {
        !self.journal.back.is_empty()
    }
    pub(crate) fn can_forward(&self) -> bool {
        !self.journal.forward.is_empty()
    }

    pub(crate) fn history_rows(&self, back: bool) -> impl Iterator<Item = Stop<'_>> {
        self.journal.entries(back).iter().rev().map(|visit| Stop {
            path: &visit.path,
            root: visit.root.as_ref(),
            query: visit.search.as_ref().map(|s| s.query.as_str()),
        })
    }

    fn save_position(&self) -> Position {
        let mut position = Position::capture(
            &self.selected,
            self.cursor,
            self.anchor,
            &self.details_scroll.scroll,
            |i| Some(self.entries.get(i)?.path.as_path().into()),
        );
        position.focus = Bookmark::save(self.item_focus, &self.grouping, self.columns());
        position.save_folds(&self.grouping);
        position.across = self.horizontal.offset();
        if let Some(cursor) = self.cursor
            && let Some(flow) = self.details_scroll.flow()
        {
            // A user may have scrolled away from focus before navigating.
            let current = (-f32::from(position.offset.x), -f32::from(position.offset.y));
            position.reveal = flow.reveal(cursor, current) == current;
        }
        position
    }

    pub(super) fn restore_position(&mut self, position: Position) {
        position.restore_folds(&mut self.grouping);
        let result = position.restore(self.entries.len(), |i| {
            (!self.grouping.is_hidden(i)).then(|| self.entries[i].path.as_path().into())
        });
        self.selected = result.selected;
        self.cursor = result.cursor;
        let focus = position
            .focus
            .resolve(&self.grouping, self.cursor, self.columns());
        self.item_focus = focus;
        self.ensure_item_focus();
        self.anchor = result.anchor;
        self.reveal = self.cursor.filter(|_| position.reveal);
        self.details_scroll.scroll.set_offset(position.offset);
        self.horizontal.set_offset(position.across);
    }

    pub(super) fn record_visit(&mut self, direction: Navigation, cx: &App) -> Option<Visit> {
        if !direction.user() || !self.committed {
            return None;
        }
        let search = self.search.as_ref().map(|session| {
            Box::new(SavedSearch {
                query: session.query.clone(),
                template: session.template.clone(),
                picked: session.picked,
                view: session.view,
                filters: session.filters,
                sort: self.sort,
                group: self.grouping.by,
                columns: self.columns.clone(),
                column_filters: self.column_filters.clone(),
            })
        });
        let view = match &self.page {
            Some(page) => View::Page(Box::new(page.snapshot(cx))),
            None => View::Rows(self.save_position()),
        };
        let folder_filters = self
            .search
            .as_ref()
            .map_or(&self.column_filters, |s| &s.folder_filters)
            .clone();
        self.journal.commit(
            direction,
            Visit {
                path: self.cwd.clone(),
                root: self.root.clone(),
                search,
                view,
                folder_filters,
            },
        )
    }

    pub(super) fn restore_visit(&mut self, visit: Visit, cx: &mut Context<Self>) {
        if let Some(search) = visit.search {
            self.resume_search(*search, cx);
        }
        match visit.view {
            View::Page(snapshot) => {
                if let Some(page) = &self.page {
                    page.restore(*snapshot, cx);
                }
            }
            View::Rows(position) => {
                if let Some(search) = self.search.as_mut() {
                    search.pending_position = Some(position);
                } else if self.selected.is_empty() {
                    self.restore_position(position);
                }
            }
        }
    }

    pub(super) fn close_search_visit(&mut self, cx: &mut Context<Self>) {
        if self.search.is_none() {
            return;
        }
        let returns_to_source = self
            .journal
            .back
            .last()
            .is_some_and(|visit| visit.search.is_none() && same_path(&visit.path, &self.cwd));
        let saved = self.record_visit(
            if returns_to_source {
                Navigation::Back(1)
            } else {
                Navigation::Visit
            },
            cx,
        );
        self.cancel_listing();
        self.restore_folder(cx);
        if let Some(saved) = saved {
            self.restore_visit(saved, cx);
        }
    }

    pub(super) fn jump(
        &mut self,
        back: bool,
        steps: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.journal.target(back, steps) else {
            return;
        };
        let direction = if back {
            Navigation::Back(steps)
        } else {
            Navigation::Forward(steps)
        };
        if !same_path(&target.path, &self.cwd) {
            self.navigate(target.path.clone(), direction, window, cx);
            return;
        }
        // A folder and its search results share the same root. Reuse the
        // snapshot the tab already owns, including scroll position and focus.
        self.query_delay = None;
        self.editor = None;
        self.cancel_listing();
        let saved = self.record_visit(direction, cx);
        if self.search.is_some() {
            self.search_input
                .update(cx, |input, cx| input.set_value("", cx));
            self.restore_folder(cx);
        }
        self.reset_address(cx);
        if let Some(saved) = saved {
            self.restore_visit(saved, cx);
        }
        self.committed_user_navigation = true;
        self.list_cues = false;
        cx.defer_in(window, |app, window, cx| {
            window.focus(&app.focus_handle(cx), cx)
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn visit(path: &str) -> Visit {
        Visit {
            path: path.into(),
            root: None,
            search: None,
            view: View::Rows(Default::default()),
            folder_filters: Default::default(),
        }
    }
    fn paths(stack: &[Visit]) -> Vec<&Path> {
        stack.iter().map(|v| v.path.as_path()).collect()
    }
    #[test]
    fn jumping_over_a_drive_keeps_it_next_in_both_directions() {
        let mut journal = Journal {
            back: ["::home", "::thispc", r"C:\"].map(visit).into(),
            forward: vec![visit("later")],
        };
        assert_eq!(journal.target(true, 2).unwrap().path, Path::new("::thispc"));
        assert!(journal.target(false, 0).is_none());
        assert!(
            journal
                .commit(Navigation::Back(4), visit("ignored"))
                .is_none()
        );
        assert_eq!(
            journal
                .commit(Navigation::Back(2), visit("folder"))
                .unwrap()
                .path,
            Path::new("::thispc")
        );
        assert_eq!(paths(&journal.back), [Path::new("::home")]);
        assert_eq!(
            paths(&journal.forward),
            ["later", "folder", r"C:\"].map(Path::new)
        );
        journal.commit(Navigation::Forward(2), visit("::thispc"));
        assert_eq!(
            paths(&journal.back),
            ["::home", "::thispc", r"C:\"].map(Path::new)
        );
        assert_eq!(paths(&journal.forward), [Path::new("later")]);
    }
    #[test]
    fn new_branches_discard_forward_pages_and_bound_memory() {
        let mut journal = Journal::default();
        for n in 0..LIMIT + 20 {
            journal.commit(Navigation::Visit, visit(&n.to_string()));
        }
        assert_eq!(journal.back.len(), LIMIT);
        assert_eq!(journal.back[0].path, Path::new("20"));
        journal.commit(Navigation::Back(5), visit("old"));
        journal.commit(Navigation::Visit, visit("new"));
        assert_eq!(journal.forward.len(), 0);
        assert_eq!(journal.target(true, 1).unwrap().path, Path::new("new"));
    }
}
