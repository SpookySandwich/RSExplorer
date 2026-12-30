//! A virtual folder is recreated when a history entry is visited. Keep only its
//! view settings and a bounded position, without keeping an enumerator alive.
use super::{Page, items::Collection};
use crate::{app::position::Position, folder_views::FolderView, listing::SortSpec};
use gpui::{App, Context, Entity};
use std::path::PathBuf;

pub(crate) struct Snapshot {
    mode: FolderView,
    sort: Option<SortSpec>,
    settings: Settings,
    columns: super::grid::Layout,
    filters: crate::listing::groups::Filters<usize>,
    arrangement: Option<super::grid::Arrangement>,
    collapsed: std::collections::HashSet<std::sync::Arc<str>>,
    position: Position<usize>,
}

pub(crate) enum Settings {
    Home(crate::home::Settings),
    Gallery {
        root: Option<PathBuf>,
    },
    Network {
        dismissed: bool,
    },
    /// Its arrangement is all it has.
    Place,
}

impl Page {
    pub fn snapshot(&self, cx: &App) -> Snapshot {
        let page = self.collection(cx);
        let items = page.items();
        let selection = &items.selection;
        let mut position = Position::capture(
            &selection.selected,
            selection.cursor,
            selection.anchor,
            &page.scroll_handle(),
            |i| page.identity(i),
        );
        position.focus = crate::app::position::Bookmark::save(
            selection.focus,
            &items.grid.groups,
            items.grid.layout.columns().map(|(key, _)| key),
        );
        if let Some(horizontal) = page.horizontal_handle() {
            position.across = horizontal.offset();
        }
        if matches!(self, Self::Home(_)) {
            // Explorer lays Home out anew each time it is reached.
            position = Position::default();
        }
        Snapshot {
            mode: items.mode,
            sort: items.sort,
            settings: page.settings(),
            position,
            columns: items.grid.layout.clone(),
            filters: items.grid.filters.clone(),
            arrangement: items.arrangement.clone(),
            collapsed: items.grid.groups.collapsed.clone(),
        }
    }

    /// Selects what the place was reached from, once it is listed.
    pub fn arrive_from(&self, path: &std::path::Path, cx: &mut App) {
        fn apply<T: Collection>(page: &Entity<T>, path: &std::path::Path, cx: &mut App) {
            page.update(cx, |page, cx| {
                // What is known of the place already is listed at once, as on going back to it.
                let settings = page.settings();
                page.restore_settings(settings, cx);
                page.items_mut().pending_position = Some(Position::on(path));
                cx.notify();
            });
        }
        match self {
            Page::ThisPc(p) => apply(p, path, cx),
            Page::Network(p) | Page::Linux(p) => apply(p, path, cx),
            // Nothing in these is a folder a tab was in.
            Page::Home(_) | Page::Gallery(_) | Page::RecycleBin(_) => {}
        }
    }

    pub fn restore(&self, snapshot: Snapshot, cx: &mut App) {
        fn apply<T: Collection>(page: &Entity<T>, snapshot: Snapshot, cx: &mut App) {
            page.update(cx, |page, cx| {
                let items = page.items_mut();
                items.mode = snapshot.mode;
                items.sort = snapshot.sort;
                items.grid.layout = snapshot.columns;
                items.grid.filters = snapshot.filters;
                items.grid.groups.collapsed = snapshot.collapsed;
                if let Some(arrangement) = snapshot.arrangement {
                    items.set_arrangement(arrangement);
                }
                page.restore_settings(snapshot.settings, cx);
                page.items_mut().pending_position = Some(snapshot.position);
                cx.notify();
            });
        }
        match self {
            Page::Home(p) => apply(p, snapshot, cx),
            Page::Gallery(p) => apply(p, snapshot, cx),
            Page::ThisPc(p) => apply(p, snapshot, cx),
            Page::Network(p) | Page::Linux(p) => apply(p, snapshot, cx),
            Page::RecycleBin(p) => apply(p, snapshot, cx),
        }
    }
}

// Called after measuring the new layout. Until enumeration finishes a partial
// feed must neither lose a selection nor override subsequent user input.
pub(crate) fn finish<T: Collection>(page: &mut T, cx: &mut Context<T>) {
    if page.items().pending_position.is_none() {
        return;
    }
    if page.loading(cx) {
        return;
    }
    let Some(position) = page.items_mut().pending_position.take() else {
        return;
    };
    let scroll = page.scroll_handle();
    let result = position.restore(page.len(), |i| page.identity(i));
    let items = page.items_mut();
    let selection = &mut items.selection;
    selection.focus = position.focus.resolve(
        &items.grid.groups,
        result.cursor,
        items.grid.layout.columns().map(|(key, _)| key),
    );
    selection.invalidate();
    selection.selected = result.selected;
    selection.cursor = result.cursor;
    selection.anchor = result.anchor;
    if scroll.offset() == Default::default() {
        scroll.set_offset(position.offset);
        if let Some(horizontal) = page.horizontal_handle() {
            horizontal.set_offset(position.across);
        }
        if let Some(cursor) = result.cursor
            && position.reveal
        {
            page.reveal(cursor);
        }
    }
    cx.notify();
}
