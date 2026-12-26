//! Context-menu selection is independent of the active tab. Preserve the
//! original focus handle while the menu owns keyboard input.

use crate::locale::{Text, tr};
use std::rc::Rc;

use gpui::{
    App, Bounds, Context, Deferred, ElementId, EntityId, FocusHandle, IntoElement, Pixels, Point,
    Subscription, Window, rgb, size,
};

use crate::{
    fluent::Theme,
    flyout::{Controller, Desktop, Dismiss, Item, Menu, Placement},
    icons::{Icon, icon},
};

use super::Workspace;

/// What a tab's own menu does to the tab it was opened on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TabCommand {
    Duplicate,
    Close,
    CloseOthers,
    CloseRight,
}

/// The rows of a tab's menu, in Explorer's order.
const TAB_MENU: [(TabCommand, Text); 4] = [
    (TabCommand::Close, Text::CloseTab),
    (TabCommand::CloseOthers, Text::CloseOtherTabs),
    (TabCommand::CloseRight, Text::CloseTabsToTheRight),
    (TabCommand::Duplicate, Text::DuplicateTab),
];

/// The menu a right press on a tab opens, until it is dismissed or one of its rows is chosen.
pub(super) struct TabMenu {
    /// The tab it acts on. Tabs shift as others close, so the tab is kept by identity.
    tab: EntityId,
    /// Where the press came in, or the tab the keyboard opened the menu of.
    anchor: Bounds<Pixels>,
    placement: Placement,
    controller: Controller,
    desktop: Desktop,
    /// Whether this tab's menu was open before.
    again: bool,
    focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    _activation: Subscription,
    _bounds: Subscription,
}

impl Workspace {
    /// Opens a tab's own menu without making the tab in front of it first, as Explorer does: at
    /// the point of a press, or over the middle of the tab for the keyboard.
    pub(super) fn open_tab_menu(
        &mut self,
        tab: EntityId,
        from: Result<Point<Pixels>, Bounds<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let return_focus = window.focused(cx);
        let focus = cx.focus_handle();
        // The menu is not dismissed when its focus moves: a tooltip on the tab it was opened
        // from can take focus for a moment, and a press outside the menu or the window losing
        // the user's attention are what close it, as in Explorer.
        let activation = cx.observe_window_activation(window, |workspace, window, cx| {
            if !window.is_window_active() {
                workspace.dismiss_tab_menu(window, cx);
            }
        });
        let bounds = cx.observe_window_bounds(window, |workspace, window, cx| {
            workspace.dismiss_tab_menu(window, cx);
        });
        window.focus(&focus, cx);
        let controller = Controller::default();
        controller.open_from_keyboard(from.is_err(), false);
        let (anchor, placement) = match from {
            Ok(point) => (
                Bounds::new(point, size(Pixels::ZERO, Pixels::ZERO)),
                Placement::Context,
            ),
            Err(tab) => (tab, Placement::Above),
        };
        let again = !self.tab_menus_seen.insert(tab);
        self.tab_menu = Some(TabMenu {
            tab,
            anchor,
            placement,
            controller,
            desktop: Desktop::new(
                window,
                anchor.center(),
                crate::shell::capture::client_work_area(),
                cx,
            ),
            again,
            focus,
            return_focus,
            _activation: activation,
            _bounds: bounds,
        });
        cx.notify();
    }

    fn dismiss_tab_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.tab_menu.take() {
            if let Some(handle) = menu.return_focus {
                window.focus(&handle, cx);
            } else {
                self.tabs[self.active].focus(window, cx);
            }
            cx.notify();
        }
    }

    /// Whether a row of the menu can be chosen for the tab it was opened on.
    fn tab_command_runs(&self, command: TabCommand, index: usize) -> bool {
        match command {
            TabCommand::CloseOthers => self.tabs.len() > 1,
            TabCommand::CloseRight => index + 1 < self.tabs.len(),
            TabCommand::Duplicate | TabCommand::Close => true,
        }
    }

    fn run_tab_command(
        &mut self,
        command: TabCommand,
        tab: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.tabs.iter().position(|candidate| candidate.id() == tab) else {
            return;
        };
        match command {
            TabCommand::Duplicate => self.duplicate(index, window, cx),
            TabCommand::Close => self.close(index, window, cx),
            TabCommand::CloseOthers | TabCommand::CloseRight => {
                // Mount only the eventual survivor. Stepping through each
                // closed tab would enumerate saved folders, create watchers,
                // and enqueue a session write for every intermediate state.
                let others = command == TabCommand::CloseOthers;
                let keep = if others {
                    index
                } else {
                    self.active.min(index)
                };
                if keep != self.active {
                    self.mount(keep, cx);
                    window.focus(&self.focus, cx);
                    self.focus_after_mount = true;
                }
                for candidate in (0..self.tabs.len()).rev() {
                    if candidate > index || (others && candidate < index) {
                        self.remove_tab(candidate, cx);
                    }
                }
                self.tabs_changed(cx);
            }
        }
    }

    /// The open tab menu, drawn over the workspace for the deferred layer to paint last.
    pub(super) fn tab_menu_overlay(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        const KEYS: &str = "RSExplorerTabMenu";
        let theme = Theme::for_window(window);
        let menu = self.tab_menu.as_ref()?;
        let tab = menu.tab;
        let index = self.tabs.iter().position(|open| open.id() == tab)?;
        let rows = TAB_MENU
            .into_iter()
            .map(|(command, label)| {
                let runs = self.tab_command_runs(command, index);
                let ink = rgb(if runs {
                    theme.text
                } else {
                    theme.menu_disabled()
                });
                let row = Item::action(tr(label), command).enabled(runs);
                match command {
                    TabCommand::Close => row
                        .shortcut("Ctrl+W")
                        .glyph(icon(Icon::SearchClear, 16., ink).into_any_element()),
                    TabCommand::Duplicate => {
                        row.glyph(icon(Icon::DuplicateTab, 16., ink).into_any_element())
                    }
                    _ => row,
                }
            })
            .collect();
        let view = cx.weak_entity();
        let desktop = &menu.desktop;
        let choose = Rc::new(
            move |result: Result<TabCommand, Dismiss>, window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |workspace, cx| {
                    workspace.dismiss_tab_menu(window, cx);
                    if let Ok(command) = result {
                        workspace.run_tab_command(command, tab, window, cx);
                    }
                });
            },
        );
        let proxy = {
            let choose = choose.clone();
            move |cx: &mut App| {
                desktop.proxy(&menu.focus, KEYS, cx, move |window, cx| {
                    choose(Err(Dismiss::Outside), window, cx)
                })
            }
        };
        if desktop.away(window) {
            return Some(proxy(cx));
        }
        let content = menu.controller.show(
            Menu::new(tr(Text::DuplicateTab), 0., rows)
                .accelerated(menu.again)
                .on_desktop(desktop),
            menu.anchor,
            menu.placement,
            desktop.key_target(window, &menu.focus),
            KEYS,
            ElementId::NamedInteger("tab-menu".into(), tab.as_u64()),
            false,
            Vec::new(),
            window,
            cx,
            desktop.dispatch(move |result, window, cx| choose(result, window, cx)),
        );
        let view = cx.weak_entity();
        let draw = move |window: &mut Window, cx: &mut App| {
            view.update(cx, |workspace, cx| workspace.tab_menu_overlay(window, cx))
                .ok()
                .flatten()
        };
        Some(desktop.settle(content, window, cx, menu.controller.hovering(), draw, proxy))
    }
}
