use crate::locale::{Text, tr, trf};

use gpui::{
    Action, AnyElement, App, Context, Div, InteractiveElement, IntoElement, KeyBinding,
    KeyDownEvent, MouseButton, MouseDownEvent, NavigationDirection, ParentElement, Render, Role,
    Stateful, StatefulInteractiveElement, Styled, Window, div, px, rgb,
};

use crate::{
    app::{Command, RSExplorer},
    context_menu, details_pane,
    fluent::Theme,
    folder_views::{self, FolderView, flow::Travel},
    icons::{Icon, command_icon, icon},
    preview,
};

#[path = "command_bar.rs"]
pub(crate) mod command_bar;
#[path = "navigation_bar.rs"]
pub(crate) mod navigation_bar;
#[path = "pane_focus.rs"]
pub(crate) mod pane_focus;
#[path = "places_rail.rs"]
mod places_rail;

pub(crate) const TOOLBAR_HEIGHT: f32 = navigation_bar::HEIGHT + command_bar::HEIGHT;

fn pane_layout(app: &RSExplorer, window: &Window) -> crate::splitter::Layout {
    let viewport = window.viewport_size();
    app.sections.panes.measure(
        viewport.width.into(),
        viewport.height.into(),
        app.layout.panes,
        app.layout.side,
    )
}

pub(crate) fn content_pane_width(app: &RSExplorer, window: &Window) -> f64 {
    pane_layout(app, window).center.into()
}

fn pane_splitter(
    leading: bool,
    layout: crate::splitter::Layout,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) -> Stateful<Div> {
    let view = cx.weak_entity();
    let (id, width) = if leading {
        ("navigation-splitter", layout.rail)
    } else {
        ("side-splitter", -layout.side)
    };
    let grip = crate::splitter::grip(id, width, window, cx, move |next, reset, _, cx| {
        let _ = view.update(cx, |app, cx| {
            let before = app.layout.panes;
            let requested = (!reset).then_some(if leading { next } else { -next });
            app.layout
                .panes
                .resize(leading, layout, app.layout.side, requested);
            if app.layout.panes != before {
                cx.notify();
            }
        });
    });
    crate::splitter::gutter(
        grip,
        leading,
        Theme::for_window(window),
        window.scale_factor(),
    )
}

#[derive(Action, Clone, Debug, PartialEq)]
#[action(namespace = rsexplorer, no_json, no_register)]
pub(crate) enum Shortcut {
    Back,
    Forward,
    Up,
    Refresh,
    RevealTree,
    Address,
    AddressList,
    Search,
    Tab(bool),
    SelectAll,
    Activate(crate::app::open::Activation),
    Space(bool, bool),
    CancelInteraction,
    NewFolder,
    Rename,
    Cut,
    Copy,
    Paste,
    Zoom(bool),
    Undo,
    Redo,
    Recycle,
    DeletePermanently,
    CopyPath,
    TogglePreview,
    ToggleDetails,
    Layout(FolderView),
    FitColumns,
    Move(Travel, bool, bool),
}

/// The keys of a list of files.
const LIST: Option<&str> = Some(
    "RSExplorerList && !RSExplorerInput && !RSExplorerColumn && !RSExplorerContextMenu && !RSExplorerFlyout",
);

/// Explorer's keys, without those that move in the list or pick a view.
fn keys() -> Vec<KeyBinding> {
    use crate::{app::open::Activation, tabs::BROWSING};
    const EXPLORER: Option<&str> =
        Some("RSExplorer && !RSExplorerInput && !RSExplorerContextMenu && !RSExplorerFlyout");
    const FOLDER: Option<&str> = Some(
        "RSExplorer && !RSExplorerTree && !RSExplorerInput && !RSExplorerContextMenu && !RSExplorerFlyout",
    );
    const ROOT: Option<&str> =
        Some("RSExplorer && !RSExplorerContextMenu && !RSExplorerFlyout && !RSExplorerTextMenu");

    vec![
        KeyBinding::new("alt-left", Shortcut::Back, BROWSING),
        KeyBinding::new("backspace", Shortcut::Back, LIST),
        KeyBinding::new("alt-right", Shortcut::Forward, BROWSING),
        KeyBinding::new("alt-up", Shortcut::Up, BROWSING),
        KeyBinding::new("f5", Shortcut::Refresh, BROWSING),
        KeyBinding::new("ctrl-r", Shortcut::Refresh, BROWSING),
        KeyBinding::new("ctrl-f5", Shortcut::Refresh, BROWSING),
        KeyBinding::new("ctrl-alt-+", Shortcut::Zoom(true), FOLDER),
        KeyBinding::new("ctrl-alt-=", Shortcut::Zoom(true), FOLDER),
        KeyBinding::new("ctrl-alt--", Shortcut::Zoom(false), FOLDER),
        KeyBinding::new("ctrl-shift-e", Shortcut::RevealTree, BROWSING),
        KeyBinding::new("ctrl-l", Shortcut::Address, BROWSING),
        KeyBinding::new("alt-d", Shortcut::Address, BROWSING),
        KeyBinding::new("ctrl-f", Shortcut::Search, BROWSING),
        KeyBinding::new("ctrl-e", Shortcut::Search, BROWSING),
        KeyBinding::new("f3", Shortcut::Search, BROWSING),
        KeyBinding::new("f4", Shortcut::AddressList, BROWSING),
        KeyBinding::new("alt-p", Shortcut::TogglePreview, BROWSING),
        KeyBinding::new("alt-shift-p", Shortcut::ToggleDetails, BROWSING),
        KeyBinding::new("tab", Shortcut::Tab(false), ROOT),
        KeyBinding::new("shift-tab", Shortcut::Tab(true), ROOT),
        KeyBinding::new("ctrl-a", Shortcut::SelectAll, LIST),
        KeyBinding::new("ctrl-+", Shortcut::FitColumns, BROWSING),
        KeyBinding::new("enter", Shortcut::Activate(Activation::Open), LIST),
        KeyBinding::new("ctrl-enter", Shortcut::Activate(Activation::Tab), LIST),
        KeyBinding::new("shift-enter", Shortcut::Activate(Activation::Window), LIST),
        KeyBinding::new("space", Shortcut::Space(false, false), LIST),
        KeyBinding::new("shift-space", Shortcut::Space(false, true), LIST),
        KeyBinding::new("ctrl-space", Shortcut::Space(true, false), LIST),
        KeyBinding::new("ctrl-shift-space", Shortcut::Space(true, true), LIST),
        KeyBinding::new("escape", Shortcut::CancelInteraction, LIST),
        KeyBinding::new("ctrl-shift-n", Shortcut::NewFolder, FOLDER),
        KeyBinding::new("f2", Shortcut::Rename, LIST),
        KeyBinding::new("ctrl-x", Shortcut::Cut, LIST),
        KeyBinding::new("ctrl-c", Shortcut::Copy, LIST),
        KeyBinding::new("ctrl-v", Shortcut::Paste, FOLDER),
        KeyBinding::new("ctrl-insert", Shortcut::Copy, LIST),
        KeyBinding::new("shift-insert", Shortcut::Paste, FOLDER),
        KeyBinding::new("ctrl-z", Shortcut::Undo, EXPLORER),
        KeyBinding::new("ctrl-y", Shortcut::Redo, EXPLORER),
        KeyBinding::new("delete", Shortcut::Recycle, LIST),
        KeyBinding::new("shift-delete", Shortcut::DeletePermanently, LIST),
        KeyBinding::new("ctrl-d", Shortcut::Recycle, LIST),
        KeyBinding::new(
            "alt-enter",
            Shortcut::Activate(Activation::Properties),
            LIST,
        ),
        KeyBinding::new("ctrl-shift-c", Shortcut::CopyPath, LIST),
    ]
}

pub fn bind_keys(cx: &mut App) {
    use crate::tabs::BROWSING;
    cx.bind_keys(keys());

    let movements = [
        (
            Travel::Horizontal(-1),
            ["left", "shift-left", "ctrl-left", "ctrl-shift-left"],
        ),
        (
            Travel::Horizontal(1),
            ["right", "shift-right", "ctrl-right", "ctrl-shift-right"],
        ),
        (
            Travel::Vertical(-1),
            ["up", "shift-up", "ctrl-up", "ctrl-shift-up"],
        ),
        (
            Travel::Vertical(1),
            ["down", "shift-down", "ctrl-down", "ctrl-shift-down"],
        ),
        (
            Travel::Page(-1),
            ["pageup", "shift-pageup", "ctrl-pageup", "ctrl-shift-pageup"],
        ),
        (
            Travel::Page(1),
            [
                "pagedown",
                "shift-pagedown",
                "ctrl-pagedown",
                "ctrl-shift-pagedown",
            ],
        ),
        (
            Travel::First,
            ["home", "shift-home", "ctrl-home", "ctrl-shift-home"],
        ),
        (
            Travel::Last,
            ["end", "shift-end", "ctrl-end", "ctrl-shift-end"],
        ),
    ];
    // Explorer's Ctrl+Shift+1 to 8 pick the View menu's layouts in menu order.
    cx.bind_keys(
        [
            ("ctrl-shift-1", FolderView::ExtraLarge),
            ("ctrl-shift-2", FolderView::Large),
            ("ctrl-shift-3", FolderView::Medium),
            ("ctrl-shift-4", FolderView::Small),
            ("ctrl-shift-5", FolderView::List),
            ("ctrl-shift-6", FolderView::Details),
            ("ctrl-shift-7", FolderView::Tiles),
            ("ctrl-shift-8", FolderView::Content),
        ]
        .into_iter()
        .map(|(key, layout)| crate::numeric_binding(cx, key, Shortcut::Layout(layout), BROWSING))
        .collect::<Vec<_>>(),
    );

    let modifiers = [(false, false), (false, true), (true, false), (true, true)];
    cx.bind_keys(movements.into_iter().flat_map(|(travel, keys)| {
        let context = LIST;
        keys.into_iter()
            .zip(modifiers)
            .map(move |(key, (ctrl, shift))| {
                KeyBinding::new(key, Shortcut::Move(travel, ctrl, shift), context)
            })
    }));
    context_menu::bind_keys(cx);
}

pub(crate) fn run_shortcut(
    app: &mut RSExplorer,
    shortcut: &Shortcut,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) {
    // Key events in a different tab (including Ctrl+W) cannot change
    // whether this list has received a navigation gesture.
    if matches!(
        shortcut,
        Shortcut::Tab(_) | Shortcut::Move(..) | Shortcut::Space(..)
    ) {
        app.list_cues = true;
    }
    // A name that was clicked waits to be edited. It does not once a key is pressed.
    app.cancel_click_rename();
    let command = match *shortcut {
        Shortcut::Back => Command::Back,
        Shortcut::Forward => Command::Forward,
        Shortcut::Up => Command::Up,
        Shortcut::Refresh => Command::Refresh,
        Shortcut::RevealTree => {
            if pane_layout(app, window).rail > 0. {
                app.places.update(cx, |tree, cx| tree.reveal_current(cx));
            }
            return;
        }
        Shortcut::Address | Shortcut::AddressList => Command::FocusAddress,
        Shortcut::Search => Command::FocusSearch,
        Shortcut::Tab(reverse) => {
            if app.editing_name(window, cx) {
                app.advance_editor(reverse, window, cx);
            } else if app.sections.commands.tab(reverse, window, cx) {
                return;
            } else if !reverse
                && app.address_editing(window, cx)
                && let Some(places) = app.sections.trail.target(window)
            {
                // The address editor and the trail occupy the same space.
                // Restoring the trail also mounts its first keyboard stop.
                window.focus(&places, cx);
                cx.notify();
            } else if reverse && app.sections.address.contains_focused(window, cx) {
                app.focus_address(window, cx);
            } else if reverse {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            return;
        }
        Shortcut::SelectAll => Command::SelectAll,
        Shortcut::Activate(kind) => kind.command(),
        Shortcut::Space(false, false) if app.typing_name() => Command::TypeToSelect(' '),
        Shortcut::Space(ctrl, shift) => Command::Space { ctrl, shift },
        Shortcut::CancelInteraction if crate::dragdrop::cancel_active(window, cx) => return,
        Shortcut::CancelInteraction => Command::CancelInteraction,
        Shortcut::NewFolder => Command::NewFolder,
        Shortcut::Rename => Command::Rename,
        Shortcut::Cut => Command::Cut,
        Shortcut::Copy => Command::Copy,
        Shortcut::Paste => Command::Paste,
        Shortcut::Zoom(larger) => Command::Zoom(larger),
        Shortcut::Undo => Command::System(crate::shell::commands::Action::Undo),
        Shortcut::Redo => Command::System(crate::shell::commands::Action::Redo),
        Shortcut::Recycle => Command::Recycle,
        Shortcut::DeletePermanently => Command::DeletePermanently,
        Shortcut::CopyPath => Command::CopyPath,
        Shortcut::TogglePreview => Command::TogglePreview,
        Shortcut::ToggleDetails => Command::ToggleDetails,
        Shortcut::Layout(layout) => Command::SetFolderView(layout),
        Shortcut::FitColumns => {
            if let Some(page) = &app.page {
                page.fit_columns(window, cx);
            } else if app.list_view() == FolderView::Details {
                app.fit_columns(None, window, cx);
            }
            return;
        }
        Shortcut::Move(direction, ctrl, shift) => Command::Move {
            direction,
            ctrl,
            shift,
        },
    };
    app.dispatch(command, window, cx);
}

/// A character typed into the file list picks an item by name, as in Explorer. A space only
/// continues a name already being typed; on its own it is left to the list.
fn type_to_select(
    app: &mut RSExplorer,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) {
    let modifiers = event.keystroke.modifiers;
    if !app.list_focus.is_focused(window)
        || modifiers.control
        || modifiers.alt
        || modifiers.platform
        || modifiers.function
    {
        return;
    }
    let Some(letter) = event
        .keystroke
        .key_char
        .as_deref()
        .and_then(|text| {
            let mut chars = text.chars();
            chars.next().filter(|_| chars.next().is_none())
        })
        .filter(|letter| !letter.is_control() && (*letter != ' ' || app.typing_name()))
    else {
        return;
    };
    cx.stop_propagation();
    app.cancel_click_rename();
    app.dispatch(Command::TypeToSelect(letter), window, cx);
}

impl Render for RSExplorer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.is_settings() {
            return crate::settings_page::render(self, window, cx).into_any_element();
        }
        self.prepare(window, cx);
        self.refresh_clipboard();
        let theme = Theme::for_window(window);
        let layout = pane_layout(self, window);
        if layout.side == 0. && self.sections.side.contains_focused(window, cx) {
            window.focus(&self.focus_handle(cx), cx);
        }
        // Either pane needs the picture, so the loader follows the selection while one is open.
        let item = (layout.side > 0.)
            .then(|| self.page.as_ref().and_then(|page| page.selected_item(cx)))
            .flatten();
        let single = item.as_ref().or_else(|| self.selected_item());
        preview::sync(
            &self.preview,
            single,
            self.layout.side,
            layout.side,
            self.operations.any() || crate::dragdrop::asking(cx),
            cx,
        );
        details_pane::sync(
            self,
            single,
            self.layout.details_visible() && layout.side > 0.,
            layout.side,
            cx,
        );
        let side = |body: Div| {
            body.id("side-pane")
                .track_focus(&self.sections.side)
                .focus_visible(crate::focus::ring_inset(theme))
                .on_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                    if !app.sections.side.is_focused(window) {
                        return;
                    }
                    // A preview scrolls by itself.
                    if app.layout.details_visible() {
                        let scroll = app.details.read(cx).scroll.clone();
                        crate::focus::scroll_keys(&scroll, event, cx);
                        cx.notify();
                    }
                }))
        };
        let preview = (layout.side > 0. && self.layout.preview_visible()).then(|| {
            side(div())
                .flex_none()
                .w(px(layout.side))
                .min_h_0()
                .overflow_hidden()
                .bg(rgb(theme.panel))
                .child(self.preview.clone())
        });
        let side_details = (layout.side > 0. && self.layout.details_visible()).then(|| {
            side(div()).flex().flex_none().min_h_0().child(
                div()
                    .flex_none()
                    .w(px(layout.side))
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(self.details.clone()),
            )
        });
        let toolbar = navigation_bar::navigation(self, window, cx);
        let rail = (layout.rail > 0.).then(|| places_rail::places(self, layout.rail, window, cx));
        let rail_splitter = rail
            .is_some()
            .then(|| pane_splitter(true, layout, window, cx));
        let side_splitter = (layout.side > 0.).then(|| pane_splitter(false, layout, window, cx));
        let header = command_bar::folder_header(self, window, cx);
        if let Some(error) = self.error.take() {
            let title = navigation_bar::searched_place(self, cx);
            crate::windows_ui::report_error(window, title, error, cx);
        }
        let banner = self.page.as_ref().and_then(|page| page.banner(theme, cx));
        let footer = status_bar(self, theme, window, cx);

        let back_listener = cx.listener(|app, _, window, cx| {
            app.dispatch(Command::Back, window, cx);
        });
        let mouse_back = cx.listener(|app, _, window, cx| {
            app.dispatch(Command::Back, window, cx);
        });
        let mouse_forward = cx.listener(|app, _, window, cx| {
            app.dispatch(Command::Forward, window, cx);
        });
        let menu = context_menu::render(self, window, cx);
        let disclosure = command_bar::disclosure_popup(self, window, cx);
        let bars = div()
            .id("toolbar-area")
            .track_focus(&self.sections.toolbar)
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .child(crate::text_mode::grayscale_text(toolbar))
            .child(crate::text_mode::grayscale_text(header))
            .children(disclosure);
        // The picture, tip and menu a drag hangs over the window.
        let drag_overlay = crate::dragdrop::overlay(&cx.weak_entity(), window, cx);
        // Every press starts at the root, so the rename editor hears one that no row, button or
        // flyout consumed, and ends there the way Explorer's does.
        let editor_press = cx.listener(|app, event: &MouseDownEvent, window, cx| {
            crate::click::begin_press(cx);
            app.context_menu.cancel_press();
            app.cancel_click_rename();
            app.editor_press_outside(event.position, window, cx);
        });
        let root = context_menu::listen(div().id("rsexplorer"), cx)
            .capture_any_mouse_down(editor_press)
            .on_key_down(cx.listener(type_to_select));
        // A special place fills the content area where a folder's items would be: Explorer
        // keeps the chrome round it and swaps only what the chrome holds.
        let details = match self.page.as_ref() {
            Some(page) => page.body(),
            None => folder_views::render(self, window, cx).into_any_element(),
        };

        let item_area = self.item_area.clone();
        root.key_context("RSExplorer")
            .tab_group()
            .on_back_gesture(back_listener)
            .on_mouse_up(MouseButton::Navigate(NavigationDirection::Back), mouse_back)
            .on_mouse_up(
                MouseButton::Navigate(NavigationDirection::Forward),
                mouse_forward,
            )
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .font_family("Segoe UI")
            .text_size(px(12.))
            .text_color(rgb(theme.text))
            // The window chrome owns the Mica backdrop and the opaque fallback.
            // Each pane fills only its own area.
            // Explorer's XAML chrome antialiases its text in grayscale; the panes below keep
            // ClearType.
            .child(self.sections.placement.get().wrap(bars))
            .children(banner)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .bg(rgb(theme.surface))
                    .children(rail)
                    .children(rail_splitter)
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_h_0()
                                    .min_w_0()
                                    // Use the actual file pane after splitting and reflow.
                                    // A new folder can inherit a different view from Windows.
                                    .on_children_prepainted(move |children, _, _| {
                                        item_area.set(
                                            children.first().map(|r| {
                                                (r.size.width.into(), r.size.height.into())
                                            }),
                                        );
                                    })
                                    // Measure the pane behind its rows, then register
                                    // its wheel listener last. The rows must cancel
                                    // their tooltip timers before a snapped scroll or
                                    // Ctrl+wheel consumes the event in capture.
                                    .relative()
                                    .child(details)
                                    .child(crate::details::zoom_gesture(cx.weak_entity()))
                                    .with_dynamic_prepaint_order(|_, _| {
                                        [1, 0].into_iter().collect()
                                    }),
                            )
                            .children(side_splitter)
                            .children(preview)
                            .children(side_details),
                    ),
            )
            .child(footer)
            .child(crate::dragdrop::listener(cx.weak_entity()))
            .children(menu)
            .children(drag_overlay)
            .into_any_element()
    }
}

/// Use the Windows number format, retaining regional grouping and discarding
/// the default decimal places for a whole item count.
pub(crate) fn format_count(n: usize) -> String {
    use windows::{
        Win32::Globalization::{GetLocaleInfoEx, GetNumberFormatEx, LOCALE_SDECIMAL},
        core::PCWSTR,
    };
    let digits = n.to_string();
    if n < 1000 {
        return digits;
    }
    let input: Vec<_> = digits.encode_utf16().chain([0]).collect();
    let mut result = [0u16; 128];
    let mut decimal = [0u16; 8];
    let (size, sep) = unsafe {
        (
            GetNumberFormatEx(
                PCWSTR::null(),
                0,
                PCWSTR(input.as_ptr()),
                None,
                Some(&mut result),
            ),
            GetLocaleInfoEx(PCWSTR::null(), LOCALE_SDECIMAL, Some(&mut decimal)),
        )
    };
    if size < 2 || sep < 2 {
        return digits;
    }
    let mut text = String::from_utf16_lossy(&result[..size as usize - 1]);
    let separator = String::from_utf16_lossy(&decimal[..sep as usize - 1]);
    if let Some(at) = text.rfind(&separator) {
        text.truncate(at);
    }
    text
}

/// "1 item" or "1,024 items".
pub(crate) fn item_count(n: usize) -> String {
    trf(item_count_text(n), &[&format_count(n)])
}

fn item_count_text(n: usize) -> Text {
    if n == 1 {
        Text::ItemCountOne
    } else {
        Text::ItemCount
    }
}

/// How many items a list has and how many are chosen, as Explorer tells accessibility tools:
/// without separators.
pub(crate) fn counted_aloud(count: usize, selected: usize) -> String {
    let items = trf(item_count_text(count), &[&count]);
    if selected == 0 {
        return items;
    }
    let chosen = trf(selected_count_text(selected), &[&selected]);
    trf(Text::ItemsAndSelected, &[&items, &chosen])
}

/// "1 item selected" or "1,024 items selected".
pub(crate) fn selected_count(n: usize) -> String {
    trf(selected_count_text(n), &[&format_count(n)])
}

fn selected_count_text(n: usize) -> Text {
    if n == 1 {
        Text::ItemSelectedOne
    } else {
        Text::ItemsSelected
    }
}

fn status_bar(
    app: &RSExplorer,
    theme: Theme,
    window: &Window,
    cx: &mut Context<RSExplorer>,
) -> Stateful<Div> {
    // A page counts its own items — This PC its drives, the Recycle Bin its recycled files —
    // as Explorer's status bar does.
    let (total, selected) = match app.page.as_ref() {
        Some(page) => page.counts(cx),
        None => (app.entries.len(), app.selected.len()),
    };
    // Explorer counts what a search found the way it counts a folder:
    // "1 item", not "1 result".
    let counting = app.page.as_ref().is_some_and(|page| page.counting(cx));
    let item_count = (!counting).then(|| item_count(total));
    let selection = (selected > 0).then(|| selected_count(selected));
    // Explorer adds the selection's total size, but only while every selected item is a file.
    let selection_size = match &app.page {
        Some(page) => page.selected_size(cx),
        None => app.selected.file_bytes(&app.entries),
    }
    .map(crate::details::format_size);
    let has_selection = selection.is_some();
    let availability = (app.page.is_none() && has_selection && app.has_status)
        .then(|| app.selected.common_provider_state(&app.entries))
        .flatten()
        .and_then(crate::details::provider_status)
        .map(|(_, text)| text);

    crate::status::bar(theme, window.scale_factor())
        .children(item_count.map(|text| crate::status::count(text, theme)))
        .children((!counting).then(|| crate::status::rule(theme, window.scale_factor())))
        .children(selection.map(|text| {
            crate::status::selection_summary(text, selection_size, theme, window.scale_factor())
        }))
        .children(has_selection.then(|| crate::status::rule(theme, window.scale_factor())))
        .children(availability.map(|text| crate::status::property(text, theme)))
        .children(availability.map(|_| crate::status::rule(theme, window.scale_factor())))
        .child(div().flex_1().min_w_0())
        .children(layout_switches(app, window, cx))
}

fn layout_switches(
    app: &RSExplorer,
    window: &Window,
    cx: &mut Context<RSExplorer>,
) -> Option<Stateful<Div>> {
    use crate::{
        page::Page,
        shell_icons::{IconKey, IconSize, IconState, ShellIcons},
        status,
    };
    let modes = &app.sections.modes;
    // Explorer omits the entire group on the two collection pages. Removing
    // it from traversal also prevents a hidden F6 or Tab stop.
    if matches!(app.page, Some(Page::Home(_) | Page::Gallery(_))) {
        modes.layout(0, 0, cx);
        return None;
    }

    let current = app.current_view(cx).preset();
    modes.layout(2, usize::from(current == FolderView::Large), cx);
    let theme = Theme::for_window(window);
    let side = status::ICON;
    let keys = IconKey::view_switches(
        IconSize::new(side, window.scale_factor()),
        theme.dark(),
        theme.contrast(),
    );
    let images = ShellIcons::visible(&keys, window.window_handle(), cx);
    let switch = |index, id: &'static str, layout: FolderView, tip: Text| {
        let glyph = match &images[index] {
            IconState::Ready(image) | IconState::Type(image) => {
                gpui::img(image.clone()).size(px(side)).into_any_element()
            }
            IconState::Absent => icon(layout.symbol(), side, rgb(theme.text)).into_any_element(),
            IconState::Pending => div().into_any_element(),
        };
        let command = Command::SetFolderView(layout);
        let enabled = app
            .page
            .as_ref()
            .is_none_or(|page| page.can_dispatch(&command, cx));
        let button = status::mode(
            id,
            layout.label(),
            glyph,
            current == layout,
            enabled,
            window,
            cx.listener(move |app, _, window, cx| app.dispatch(command.clone(), window, cx)),
        )
        .tooltip(move |_, cx| tooltip(tr(tip), "", cx));
        modes.item(button, index)
    };
    Some(
        div()
            .id("layout-switches")
            .role(Role::RadioGroup)
            .aria_label(tr(Text::ViewModes))
            .flex()
            .flex_none()
            .items_center()
            .child(switch(
                0,
                "details-switch",
                FolderView::Details,
                Text::DetailsModeTip,
            ))
            .child(switch(
                1,
                "large-switch",
                FolderView::Large,
                Text::LargeModeTip,
            )),
    )
}

/// A flat button with a square pointer target and a separate glyph tint.
#[allow(clippy::too_many_arguments)]
pub(super) fn bar_button(
    id: &'static str,
    label: impl Into<gpui::SharedString>,
    shortcut: &'static str,
    symbol: Icon,
    glyph: f32,
    box_size: f32,
    enabled: bool,
    command: Command,
    theme: Theme,
    cx: &Context<RSExplorer>,
) -> AnyElement {
    use crate::button::FieldAction;
    let button = crate::button::Bar::icon(id, label, shortcut, box_size);
    let button = match command {
        Command::ClearSearch => button.field_action(FieldAction::Clear),
        Command::Back
        | Command::Forward
        | Command::Up
        | Command::Refresh
        | Command::StopLoading => button.navigation(),
        _ => button,
    };
    button.render(
        command_icon(symbol, glyph, enabled, theme),
        enabled,
        theme,
        cx,
        cx.listener(move |app, _, window, cx| {
            if matches!(
                command,
                Command::Cut | Command::Copy | Command::Paste | Command::Recycle
            ) {
                app.dispatch(Command::FocusList, window, cx);
            }
            app.dispatch(command.clone(), window, cx);
        }),
    )
}

pub(crate) use crate::tooltip::{tooltip, tooltip_body};

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{KeyContext, Keymap, Keystroke};

    /// Explorer has two keys for each of these.
    #[test]
    fn insert_does_what_c_and_v_do() {
        let map = Keymap::new(keys());
        let contexts =
            ["RSExplorer", "RSExplorerList"].map(|name| KeyContext::parse(name).unwrap());
        let does = |key: &'static str| {
            let (bindings, waits) =
                map.bindings_for_input(&[Keystroke::parse(key).unwrap()], &contexts);
            assert!(!waits, "{key}");
            bindings[0].action().boxed_clone()
        };
        for (key, other, expected) in [
            ("ctrl-insert", "ctrl-c", Shortcut::Copy),
            ("shift-insert", "ctrl-v", Shortcut::Paste),
        ] {
            assert!(does(key).partial_eq(&expected) && does(other).partial_eq(&expected));
        }
    }
}
