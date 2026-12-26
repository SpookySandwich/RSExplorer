//! F6 visits the visible Explorer sections of the window. Tab and arrows
//! remain local to the controls in each section.
use crate::{app::RSExplorer, focus, folder_views::FolderView, page::Page};
use gpui::{App, FocusHandle, Window};

pub(crate) struct Sections {
    pub toolbar: FocusHandle,
    pub address: FocusHandle,
    pub trail: focus::Row,
    pub search: FocusHandle,
    pub placement: std::cell::Cell<crate::auto_hide::Placement>,
    pub commands: focus::Toolbar,
    pub tree: FocusHandle,
    pub headers: focus::Row,
    pub panes: crate::splitter::State,
    pub side: FocusHandle,
    pub modes: focus::Row,
}

impl Sections {
    pub fn new(cx: &App) -> Self {
        Self {
            toolbar: cx.focus_handle().tab_stop(false),
            address: focus::tab_stop(cx),
            trail: focus::Row::default(),
            search: cx.focus_handle().tab_stop(false),
            placement: Default::default(),
            commands: focus::Toolbar::new(cx),
            tree: focus::tab_stop(cx),
            headers: focus::Row::default(),
            panes: Default::default(),
            side: focus::tab_stop(cx),
            modes: focus::Row::default(),
        }
    }
}

#[derive(PartialEq, Eq, Debug, Clone, Copy)]
enum Pane {
    Tabs,
    Tree,
    Content,
    Headers,
    Side,
    Status,
}

const FOLDER: &[Pane] = &[
    Pane::Tabs,
    Pane::Tree,
    Pane::Content,
    Pane::Headers,
    Pane::Side,
    Pane::Status,
];
const COLLECTION: &[Pane] = &[Pane::Tabs, Pane::Content, Pane::Tree];

fn neighbor(
    order: &[Pane],
    current: Pane,
    backwards: bool,
    enabled: impl Fn(Pane) -> bool,
) -> Pane {
    let here = order.iter().position(|p| *p == current).unwrap_or(0);
    (1..=order.len())
        .map(|i| {
            let delta = if backwards { order.len() - i } else { i };
            order[(here + delta) % order.len()]
        })
        .find(|p| enabled(*p))
        .unwrap_or(Pane::Tabs)
}

pub(crate) fn target(
    app: &RSExplorer,
    tabs: &FocusHandle,
    backwards: bool,
    window: &Window,
    cx: &App,
) -> FocusHandle {
    let sections = &app.sections;
    let layout = super::pane_layout(app, window);
    let order = if matches!(app.page, Some(Page::Home(_) | Page::Gallery(_))) {
        COLLECTION
    } else {
        FOLDER
    };
    let content = app.focus_handle(cx);
    let headers = (app.current_view(cx) == FolderView::Details)
        .then(|| match &app.page {
            Some(page) => page.header_focus(window, cx),
            None => sections.headers.target(window),
        })
        .flatten();
    let modes = sections.modes.target(window);
    let handle = |pane: Pane| match pane {
        Pane::Tabs => Some(tabs),
        Pane::Tree => (layout.rail > 0.).then_some(&sections.tree),
        Pane::Content => Some(&content),
        Pane::Headers => headers.as_ref(),
        Pane::Side => (layout.side > 0.).then_some(&sections.side),
        Pane::Status => modes.as_ref(),
    };
    // The Details header can be a child of the content focus group. Prefer
    // an exact match to prevent a cycle between the list and its header.
    let current = order
        .iter()
        .copied()
        .find(|p| handle(*p).is_some_and(|h| h.is_focused(window)))
        .or_else(|| {
            order
                .iter()
                .copied()
                .find(|p| handle(*p).is_some_and(|h| h.contains_focused(window, cx)))
        })
        .unwrap_or(Pane::Tabs);
    handle(neighbor(order, current, backwards, |p| handle(p).is_some()))
        .unwrap_or(tabs)
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pane_cycles_are_invertible_for_every_visible_subset() {
        for order in [FOLDER, COLLECTION] {
            for mask in 0..1usize << order.len() {
                let present =
                    |p| matches!(p, Pane::Tabs | Pane::Content) || (mask & (1 << p as usize)) != 0;
                for &p in order.iter().filter(|&&p| present(p)) {
                    let next = neighbor(order, p, false, present);
                    assert!(present(next));
                    assert_ne!(next, p);
                    assert_eq!(neighbor(order, next, true, present), p);
                }
            }
        }
    }
}
