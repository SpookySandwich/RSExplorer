use crate::locale::{Text, tr, trf};
use std::{cell::Cell, path::Path, rc::Rc};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Bounds, Context, Deferred, Div, Entity, FocusHandle, InteractiveElement, KeyDownEvent,
    MouseButton, ParentElement, Pixels, Point, Role, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Subscription, Window, div, px, rgb,
};

use crate::{
    app::{Command, RSExplorer, Stop},
    fluent::Theme,
    flyout::{Controller, Desktop, Dismiss, Item, Menu, Placement},
    icons::Icon,
    input::TextInput,
    places_tree::THIS_PC_PLACE,
    volumes::Volumes,
};

use super::bar_button;

#[path = "navigation_bar/address.rs"]
mod address;
#[path = "navigation_bar/completion.rs"]
mod completion;
#[path = "navigation_bar/picker.rs"]
mod picker;
pub(crate) use address::{known_address, namespace_path, resolve_address, shell_address};

/// Maximum entries shown in a Back or Forward dropdown, matching Explorer's visible list.
const HISTORY_ROWS: usize = 16;

#[path = "breadcrumbs.rs"]
mod breadcrumbs;

pub(super) const HEIGHT: f32 = 49.;
/// The address and the buttons, and what is above them.
const FIELD: f32 = 32.;
const FIELD_TOP: f32 = 8.;
const FIELD_BORDER: f32 = 1.;
/// A line in the search box, and what is above and below it, from its edge inwards.
const SEARCH_LINE: f32 = 18.62;
const SEARCH_AROUND: [f32; 4] = [2., 3., 3., 5.];
/// The magnifier's button from the box's right and upper edge, and its glyph from the same.
const MAGNIFIER: [f32; 2] = [4., 5.];
const GLYPH_AFTER: [f32; 3] = [4.9, 6., 2.];
const GLYPH_ABOVE: [f32; 4] = [3., 3., 3., 1.];
const GLYPH: f32 = 12.;
/// From the search box to the end of the row, in two margins.
const SEARCH_AFTER: [f32; 2] = [1., 10.];

/// Where the controls stand in the row, from its upper edge.
#[derive(Debug, PartialEq)]
struct Heights {
    field_top: f32,
    search_top: f32,
    search: f32,
}

impl Heights {
    /// The search box is as high as its line needs, which between the round scales is a pixel
    /// more than the rest. They all share one middle.
    fn new(scale: f32) -> Self {
        use crate::text_mode::{laid_out, laid_sum};
        let line = (SEARCH_LINE * scale).ceil() / scale;
        let search = (line + laid_sum(&SEARCH_AROUND, scale)).max(laid_out(FIELD, scale));
        // XAML halves this in points. At 125% it comes out just under half a pixel and at 150%
        // just over it, and here it has to as well.
        let search_pixels = (search * scale).round();
        let over = search_pixels / scale - FIELD;
        let lift = laid_out(over / 2., scale);
        let half = ((search_pixels - (FIELD * scale).round()) / 2.).ceil() / scale;
        // The tabs above are rounded apart from this.
        let field_top =
            laid_out(TABS_HEIGHT + FIELD_TOP, scale) + half - crate::tabs::strip_height(scale);
        Self {
            field_top,
            search_top: field_top - lift,
            search,
        }
    }

    /// How much higher the search box is than the address.
    fn over(&self) -> f32 {
        (self.search - FIELD).max(0.)
    }
}

const TABS_HEIGHT: f32 = crate::tabs::TOP_HEIGHT - crate::view::TOOLBAR_HEIGHT;

#[cfg(test)]
mod height_tests {
    use super::Heights;

    #[test]
    fn the_controls_stand_where_file_explorer_has_them() {
        // In pixels: above the address, above the search box, the search box, the command bar.
        for (scale, expected) in [
            (1., [8., 8., 32., 47.]),
            (1.25, [10., 10., 41., 58.]),
            (1.5, [13., 12., 49., 70.]),
            (1.75, [13., 13., 56., 81.]),
            (2., [16., 16., 64., 94.]),
        ] {
            let heights = Heights::new(scale);
            let bar = crate::view::command_bar::height(scale);
            let pixels = [heights.field_top, heights.search_top, heights.search, bar]
                .map(|points| (points * scale).round());
            assert_eq!(pixels, expected, "at {scale}");
        }
    }
}

pub(super) fn navigation(
    app: &RSExplorer,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) -> Stateful<Div> {
    let theme = Theme::navigation(window, cx);
    // Explorer's address row: 11 points in from the window edge, 48-point button pitch, a
    // search box 11 points from the right edge with 8 points of air before it, and the pill
    // taking the rest.
    let padding = px(11.);
    let gap = px(0.);
    let button_gap = px(16.);
    let search_gap = px(8.);
    // The 415, 537, 787 and 1387 point clients give Search 47, 84, 159
    // and 339 points. The editor clips its hint at narrower widths.
    let window_width = window.viewport_size().width.to_f64() as f32;
    let search_width = px((248. + (window_width - 1084.) * 0.3).max(0.));
    let scale = window.scale_factor();
    let heights = Heights::new(scale);
    // What the row has from the search box's gap on is rounded as one, and then the margins are.
    let search_laid = {
        use crate::text_mode::{laid_out, laid_sum};
        let after: f32 = SEARCH_AFTER.iter().sum();
        laid_out(f32::from(search_width + search_gap) + after, scale)
            - laid_out(search_gap.into(), scale)
            - laid_sum(&SEARCH_AFTER, scale)
    };
    let toolbar_chrome =
        padding * 2. + px(32.) * 4. + button_gap * 3. + px(14.) + search_gap + search_width;
    let width = window.viewport_size().width - toolbar_chrome;
    let volumes = Volumes::shared(cx);
    let showing = app
        .search_query()
        .map_or_else(|| searched_place(app, cx), |query| query.to_owned().into());
    let controls = [
        (
            "up",
            up_label(app, volumes.read(cx)),
            "Alt+Up",
            Icon::Up,
            app.can_up(),
            Command::Up,
        ),
        if app.busy() {
            (
                "stop-loading",
                trf(Text::StopLoading, &[&showing]).into(),
                "Esc",
                Icon::SearchClear,
                true,
                Command::StopLoading,
            )
        } else {
            (
                "refresh",
                trf(Text::RefreshNamed, &[&showing]).into(),
                "F5",
                Icon::Refresh,
                true,
                Command::Refresh,
            )
        },
    ];
    let menu_state = window.use_keyed_state(("history-menu-state", cx.entity_id()), cx, |_, cx| {
        MenuState {
            menu: None,
            focus: cx.focus_handle(),
            rects: Default::default(),
        }
    });
    let mut completions = None;
    let address = if app.address_editing(window, cx) {
        let field = input_frame("address-frame", &app.address, true, None, theme, window, cx)
            .track_focus(&app.address_edit_focus)
            .children((!app.address.read(cx).value().is_empty()).then(|| {
                let mut secondary = theme;
                secondary.text = theme.placeholder;
                div().mr(px(2.)).child(
                    crate::button::Bar::icon("clear-address", tr(Text::Clear), "", 32.)
                        .field_action(crate::button::FieldAction::Clear)
                        .render(
                            crate::icons::command_icon(Icon::SearchClear, 12., true, secondary),
                            true,
                            theme,
                            cx,
                            cx.listener(|app, _, window, cx| {
                                app.address.update(cx, |input, cx| {
                                    input.set_value("", cx);
                                    window.focus(&input.focus_handle(), cx);
                                });
                            }),
                        ),
                )
            }));
        let (frame, popup) = completion::attach(field, app, window, cx);
        completions = popup;
        frame
    } else {
        let trail = if app.search_query().is_some() {
            // Explorer leaves the trail behind while results are showing and names the search.
            breadcrumbs::render_search(
                &app.sections.trail,
                searched_place(app, cx),
                theme,
                window,
                cx,
            )
        } else {
            // A flat folder can have tens of thousands of files and no children.
            // Check it once per listing, never once per hover or caret frame.
            let children =
                window.use_keyed_state(("address-children", cx.entity_id()), cx, |_, _| {
                    std::cell::Cell::new((u64::MAX, false))
                });
            let children = children.read(cx);
            if children.get().0 != app.rows_revision {
                children.set((
                    app.rows_revision,
                    app.entries.iter().any(|entry| entry.is_dir),
                ));
            }
            breadcrumbs::render(app, children.get().1, width, theme, window, cx)
        };
        trail
            .track_focus(&app.sections.address)
            .capture_any_mouse_down(|_, window, _| window.prevent_default())
    }
    .role(Role::Group)
    .aria_label(tr(Text::AddressBar))
    .aria_keyshortcuts("Ctrl+L Alt+D");
    let buttons: Vec<_> = controls
        .into_iter()
        .map(|(id, label, shortcut, symbol, enabled, command)| {
            bar_button(
                id, label, shortcut, symbol, 12., 32., enabled, command, theme, cx,
            )
        })
        .collect();
    let back = history_button(&menu_state, History::Back, app, theme, cx);
    let forward = history_button(&menu_state, History::Forward, app, theme, cx);

    div()
        .id("navigation")
        .role(Role::Toolbar)
        .flex()
        .items_start()
        .flex_none()
        .w_full()
        // The row is 48 points of content plus Explorer's one-point rule below it.
        .h(px(HEIGHT))
        .gap(gap)
        .pl(padding)
        .pr(px(crate::text_mode::laid_sum(&SEARCH_AFTER, scale)))
        .bg(theme.navigation_fill())
        .border_b_1()
        .border_color(rgb(theme.border))
        .child(crate::focus::arrows(
            div()
                .flex()
                .flex_none()
                .items_center()
                .mt(px(heights.field_top))
                .gap(button_gap)
                .child(back)
                .child(forward)
                .children(buttons),
            &app.sections.toolbar,
        ))
        // The address ends where its own width is rounded to, not where the search box begins.
        .child(
            address
                .mt(px(heights.field_top))
                .ml(px(14.))
                .flex_none()
                .flex_basis(px(crate::text_mode::laid_out(
                    f32::from(width).max(0.),
                    scale,
                ))),
        )
        .child(
            search_controls(app, px(search_laid), heights.search, theme, window, cx)
                .mt(px(heights.search_top))
                .ml_auto(),
        )
        .children(history_menu(&menu_state, app, window, cx))
        .children(breadcrumbs::chevron_menu(window, cx))
        .children(completions)
}

/// The trail, completion and history lists share Explorer's open gestures.
fn activate_path(
    workspace: &Entity<RSExplorer>,
    path: &Path,
    event: &gpui::ClickEvent,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    if !event.standard_click() && !event.is_middle_click() {
        return;
    }
    cx.stop_propagation();
    let modifiers = event.modifiers();
    if event.is_middle_click() || modifiers.control {
        window.focus(&workspace.read(cx).focus_handle(cx), cx);
        window.dispatch_action(Box::new(crate::tabs::OpenInTab(path.to_owned())), cx);
    } else if modifiers.shift {
        let _ = crate::windows_ui::new_window(Some(path.to_owned()), cx);
    } else {
        workspace.update(cx, |app, cx| {
            app.dispatch(Command::NavigateTo(path.to_owned()), window, cx);
        });
    }
}

/// Which history list a dropdown shows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum History {
    Back,
    Forward,
}

pub(super) struct HistoryMenu {
    direction: History,
    anchor: Bounds<Pixels>,
    placement: Placement,
    controller: Controller,
    desktop: Desktop,
    focus: FocusHandle,
    _blur: Subscription,
    _activation: Subscription,
    _bounds: Subscription,
}

/// Right-clicking a navigation arrow opens its history.
fn history_button(
    menu_state: &Entity<MenuState>,
    direction: History,
    app: &RSExplorer,
    theme: Theme,
    cx: &mut Context<RSExplorer>,
) -> Stateful<Div> {
    let (id, plain, named, shortcut, symbol, enabled, command) = match direction {
        History::Back => (
            "back",
            Text::Back,
            Text::BackTo,
            "Alt+Left",
            Icon::Back,
            app.can_back(),
            Command::Back,
        ),
        History::Forward => (
            "forward",
            Text::Forward,
            Text::ForwardTo,
            "Alt+Right",
            Icon::Forward,
            app.can_forward(),
            Command::Forward,
        ),
    };
    let volumes = Volumes::shared(cx);
    let tip = app
        .history_rows(direction == History::Back)
        .next()
        .map_or_else(
            || SharedString::from(tr(plain)),
            |stop| trf(named, &[&visited(&stop, volumes.read(cx))]).into(),
        );
    let button = crate::button::Bar::icon(id, tr(plain), shortcut, 32.)
        .tip(tip)
        .navigation()
        .render(
            crate::icons::command_icon(symbol, 12., enabled, theme),
            enabled,
            theme,
            cx,
            cx.listener(move |app, _, window, cx| app.dispatch(command.clone(), window, cx)),
        );
    let rect = menu_state.read(cx).rects[usize::from(direction == History::Back)].clone();
    let pair = div()
        .on_children_prepainted({
            let rect = rect.clone();
            move |bounds, _, _| rect.set(bounds.first().copied().unwrap_or_default())
        })
        .id(("history-pair", usize::from(direction == History::Back)))
        .flex()
        .flex_none()
        .items_center()
        .child(button);
    if !enabled {
        return pair;
    }
    let state = menu_state.clone();
    let keys = menu_state.clone();
    pair.on_key_down(move |event: &KeyDownEvent, window, cx| {
        let key = &event.keystroke;
        let menu = key.key == "menu" && !key.modifiers.modified()
            || key.key == "f10" && key.modifiers == gpui::Modifiers::shift();
        if menu {
            cx.stop_propagation();
            keys.update(cx, |state, cx| {
                open_history(state, direction, Err(rect.get()), window, cx);
            });
        }
    })
    // A press of the right button anywhere on the arrow opens its own list.
    .on_mouse_down(
        MouseButton::Right,
        move |event: &gpui::MouseDownEvent, window, cx| {
            cx.stop_propagation();
            state.update(cx, |state, cx| {
                open_history(state, direction, Ok(event.position), window, cx);
            });
        },
    )
}

/// Dropdown state lives beside the pane in the window, like the Sort and View disclosures.
pub(super) struct MenuState {
    menu: Option<HistoryMenu>,
    focus: FocusHandle,
    /// Where Forward and Back were last painted.
    rects: [Rc<Cell<Bounds<Pixels>>>; 2],
}

fn open_history(
    state: &mut MenuState,
    direction: History,
    from: Result<Point<Pixels>, Bounds<Pixels>>,
    window: &mut Window,
    cx: &mut Context<MenuState>,
) {
    let focus = state.focus.clone();
    let blur = cx.on_blur(&focus, window, |state, _, cx| {
        if state.menu.take().is_some() {
            cx.notify();
        }
    });
    let activation = cx.observe_window_activation(window, |state, window, cx| {
        if !window.is_window_active() && state.menu.take().is_some() {
            cx.notify();
        }
    });
    let bounds = cx.observe_window_bounds(window, |state, _, cx| {
        if state.menu.take().is_some() {
            cx.notify();
        }
    });
    window.focus(&focus, cx);
    let controller = Controller::default();
    controller.open_from_keyboard(from.is_err(), false);
    // At the pointer, or under the button for the keyboard.
    let (anchor, placement) = match from {
        Ok(point) => (
            Bounds::new(point, gpui::Size::default()),
            Placement::Context,
        ),
        Err(button) => (button, Placement::BelowStart),
    };
    state.menu = Some(HistoryMenu {
        direction,
        anchor,
        placement,
        controller,
        desktop: Desktop::new(
            window,
            anchor.center(),
            crate::shell::capture::client_work_area(),
            cx,
        ),
        focus,
        _blur: blur,
        _activation: activation,
        _bounds: bounds,
    });
    cx.notify();
}

fn dismiss_history(state: &Entity<MenuState>, cx: &mut gpui::App) {
    state.update(cx, |state, cx| {
        if state.menu.take().is_some() {
            cx.notify();
        }
    });
}

fn choose_history(
    state: &Entity<MenuState>,
    workspace: &Entity<RSExplorer>,
    direction: History,
    index: usize,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    dismiss_history(state, cx);
    let command = match (index, direction) {
        (0, History::Back) => Command::Back,
        (0, History::Forward) => Command::Forward,
        _ => Command::JumpHistory {
            back: direction == History::Back,
            steps: index + 1,
        },
    };
    workspace.update(cx, |app, cx| app.dispatch(command, window, cx));
}

fn history_menu(
    state: &Entity<MenuState>,
    app: &RSExplorer,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) -> Option<Deferred> {
    let volumes = Volumes::shared(cx);
    let menu = state.read(cx).menu.as_ref()?;
    let direction = menu.direction;
    let names: Vec<_> = app
        .history_rows(direction == History::Back)
        .take(HISTORY_ROWS)
        .map(|stop| visited(&stop, volumes.read(cx)))
        .collect();
    let desktop = menu.desktop.clone();
    let owned = window.window_handle() == desktop.owner;
    if names.is_empty() || owned && !menu.focus.is_focused(window) {
        dismiss_history(state, cx);
        return None;
    }
    let (focus, controller) = (menu.focus.clone(), menu.controller.clone());
    let (anchor, placement) = (menu.anchor, menu.placement);
    let label = match direction {
        History::Back => tr(Text::Back),
        History::Forward => tr(Text::Forward),
    };
    // The words of the longest row, with what a row has beside them, and no less than XAML's
    // narrowest menu.
    let width = names
        .iter()
        .map(|name| crate::text_mode::control_width(name, 14., window) + 30.)
        .fold(96., f32::max);
    let rows = names
        .into_iter()
        .enumerate()
        .map(|(index, name)| Item::action(name, index))
        .collect();
    let workspace = cx.entity();
    let keys = state.clone();
    let choose = Rc::new(
        move |chosen, window: &mut Window, cx: &mut gpui::App| match chosen {
            Ok(index) => choose_history(&keys, &workspace, direction, index, window, cx),
            Err(_) => {
                dismiss_history(&keys, cx);
                window.focus(&workspace.read(cx).focus_handle(cx), cx);
            }
        },
    );
    let proxy = {
        let (desktop, focus, choose) = (desktop.clone(), focus.clone(), choose.clone());
        move |cx: &mut gpui::App| {
            desktop.proxy(&focus, picker::KEYS, cx, move |window, cx| {
                choose(Err(Dismiss::Outside), window, cx)
            })
        }
    };
    if desktop.away(window) {
        return Some(proxy(cx));
    }
    let content = controller.show(
        Menu::new(label, width, rows).on_desktop(&desktop),
        anchor,
        placement,
        desktop.key_target(window, &focus),
        picker::KEYS,
        "history-menu".into(),
        false,
        Vec::new(),
        window,
        cx,
        desktop.dispatch(move |chosen, window, cx| choose(chosen, window, cx)),
    );
    let (view, state) = (cx.weak_entity(), state.downgrade());
    let draw = move |window: &mut Window, cx: &mut gpui::App| {
        let state = state.upgrade()?;
        view.update(cx, |app, cx| history_menu(&state, app, window, cx))
            .ok()
            .flatten()
    };
    Some(desktop.settle(content, window, cx, controller.hovering(), draw, proxy))
}

/// Explorer's name for a place it has been: its folder, or the words that were searched for.
fn visited(stop: &Stop, volumes: &Volumes) -> SharedString {
    let name = match stop.root {
        Some(root) if root.is(stop.path) => SharedString::from(root.name.clone()),
        _ if stop.path == Path::new(THIS_PC_PLACE) => tr(Text::ThisPc).into(),
        _ => volumes.place_name(stop.path),
    };
    stop.query.map_or(name, |query| query.to_owned().into())
}

/// "Up to "Pictures" (Alt + Up Arrow)".
fn up_label(app: &RSExplorer, volumes: &Volumes) -> SharedString {
    app.up_target().map_or_else(
        || tr(Text::UpOneLevel).into(),
        |path| {
            let mut place = if path == Path::new(THIS_PC_PLACE) {
                tr(Text::ThisPc).into()
            } else {
                app.place_name(path, volumes)
            };
            // From results Explorer names the results themselves.
            if app.search_query().is_some() {
                place = trf(Text::SearchResultsIn, &[&place]).into();
            }
            trf(Text::UpTo, &[&place]).into()
        },
    )
}

/// The place a search runs in, named as a tab names it: "Search Windows-SSD (C:)" for the box
/// and "Search Results in Windows-SSD (C:)" for the address bar.
pub(super) fn searched_place(app: &RSExplorer, cx: &mut Context<RSExplorer>) -> SharedString {
    match (
        app.source_page(),
        app.committed_directory().or_else(|| app.loading_path()),
    ) {
        (Some(page), _) => page.title(),
        (None, Some(path)) => app.place_name(path, Volumes::shared(cx).read(cx)),
        (None, None) => SharedString::from(tr(Text::ThisPc)),
    }
}

/// A narrower window cuts the field off at its end.
const SEARCH_MIN: f32 = 64.;

fn search_controls(
    app: &RSExplorer,
    width: gpui::Pixels,
    height: f32,
    theme: Theme,
    window: &Window,
    cx: &mut Context<RSExplorer>,
) -> Stateful<Div> {
    let focused = app.search_input.read(cx).focus_handle().is_focused(window);
    let clearable = focused && !app.search_input.read(cx).value().is_empty();
    let folder = searched_place(app, cx);
    let hint = SharedString::from(format!(" {}", trf(Text::SearchIn, &[&folder])));
    app.search_input
        .update(cx, |input, _| input.set_accessible_label(hint.clone()));
    let compact = width < px(152.);
    let mut secondary = theme;
    secondary.text = theme.placeholder;
    use crate::{button::FieldAction, text_mode::laid_sum};
    let scale = window.scale_factor();
    let laid = |length| crate::text_mode::laid_out(length, scale);
    let border = laid(FIELD_BORDER);
    let magnifier_top = laid(MAGNIFIER[1]);
    let surface = FieldAction::Search { left: 0., top: 0. }.surface().0;
    let magnifier = FieldAction::Search {
        left: border + laid(MAGNIFIER[0]) + laid(surface)
            - laid_sum(&GLYPH_AFTER, scale)
            - laid(GLYPH),
        top: laid_sum(&GLYPH_ABOVE, scale) - magnifier_top,
    };
    let search = input_frame(
        "search-frame",
        &app.search_input,
        false,
        Some(hint),
        theme,
        window,
        cx,
    )
    .min_w(px(SEARCH_MIN))
    .h(px(height))
    // Preserve space for a short query in the 84-point field without hiding either action.
    .gap(px(if compact && clearable { 0. } else { 2. }))
    .children(clearable.then(|| {
        bar_button(
            "clear-search",
            tr(Text::Clear),
            "",
            Icon::SearchClear,
            12.,
            if compact { 18. } else { 32. },
            true,
            Command::ClearSearch,
            secondary,
            cx,
        )
    }))
    // Explorer puts the magnifier at the right end of the field.
    .child(
        div()
            .ml(px(if clearable && !compact { 1. } else { 0. }))
            .mr(px(MAGNIFIER[0]))
            .self_start()
            .mt(px(magnifier_top - border))
            .child({
                let theme = if focused { secondary } else { theme };
                crate::button::Bar::icon("search-folder", tr(Text::Search), "", surface)
                    .field_action(magnifier)
                    .render(
                        crate::icons::command_icon(Icon::SearchSubmit, GLYPH, true, theme),
                        true,
                        theme,
                        cx,
                        cx.listener(|app, _, window, cx| {
                            app.dispatch(Command::SubmitSearch, window, cx)
                        }),
                    )
            }),
    );
    div()
        .id("folder-search")
        .track_focus(&app.sections.search)
        .role(Role::Search)
        .aria_label(trf(Text::SearchIn, &[&folder]))
        .aria_keyshortcuts("Ctrl+F Ctrl+E")
        .flex()
        .items_center()
        .flex_none()
        .w(width)
        .overflow_hidden()
        .child(search)
}

fn input_frame(
    id: &'static str,
    input: &Entity<TextInput>,
    address: bool,
    placeholder: Option<SharedString>,
    theme: Theme,
    window: &Window,
    cx: &Context<RSExplorer>,
) -> Stateful<Div> {
    let field = input.read(cx);
    let focus = field.focus_handle();
    let focused = focus.is_focused(window);
    let active_focus = focused && window.is_window_active();
    let hint = placeholder.filter(|_| field.value().is_empty());
    // Explorer's fields carry no outline at rest; the fill alone marks the boundary. While one
    // holds the keyboard a hairline draws its edge, and the accent runs along its foot, as the
    // WinUI text field Explorer borrows for it does.
    let border = if active_focus {
        theme.border
    } else {
        theme.control
    };
    let editor = div()
        .flex()
        .flex_1()
        // Keep a caret and the start of the hint ahead of the magnifier.
        .min_w(px(if hint.is_some() { 29. } else { 0. }))
        .h_full()
        .items_center()
        .gap(px(8.))
        // Search keeps its hint while empty. The hint begins with a space,
        // which leaves room for the insertion point.
        .pl(px(10.))
        .pr(px(if hint.is_some() {
            8.
        } else if address {
            2.
        } else {
            0.
        }))
        // Explorer's address and search text is 14 points, larger than the chrome's 12.
        .text_size(px(14.))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            focus.focus(window, cx)
        })
        .child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(input.clone())
                .children(hint.map(|text| {
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h_full()
                        .flex()
                        .items_center()
                        // Explorer's placeholder is the field's own pale grey.
                        .text_color(rgb(theme.placeholder))
                        .font(crate::text_mode::control_font())
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(div().flex_none().child(text))
                })),
        );

    let focus_line = active_focus.then(|| {
        div()
            .absolute()
            .bottom_0()
            .left(px(1.))
            .right(px(1.))
            .h(px(2.))
            .bg(rgb(theme.field_accent()))
    });

    address_frame(id, theme, border)
        .border_b(px(0.))
        .pl(px(0.))
        .pr(px(if address { 1. } else { 0. }))
        .pb(px(1.))
        .bg(if active_focus {
            if address {
                theme.address_edit_fill()
            } else {
                rgb(theme.window)
            }
        } else {
            theme.navigation_field()
        })
        .when(!address && !active_focus, |field| {
            field.hover(move |style| style.bg(theme.navigation_field_over()))
        })
        .child(editor)
        .children(focus_line)
}

fn address_frame(id: &'static str, theme: Theme, border: u32) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .flex()
        .flex_1()
        .min_w_0()
        .h(px(32.))
        .items_center()
        .gap(px(2.))
        .px(px(1.))
        .overflow_hidden()
        .bg(theme.navigation_field())
        .rounded(px(4.))
        .border(px(FIELD_BORDER))
        .border_color(if theme.contrast() {
            rgb(theme.border)
        } else if border == theme.control {
            gpui::transparent_black().into()
        } else {
            rgb(border)
        })
}
