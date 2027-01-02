#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod app_icon;
#[path = "ui/controls/auto_hide.rs"]
mod auto_hide;
#[path = "ui/primitives/balloon.rs"]
mod balloon;
#[path = "ui/controls/breadcrumb_bar.rs"]
mod breadcrumb_bar;
#[path = "ui/controls/button.rs"]
mod button;
mod cache;
#[path = "ui/primitives/carried.rs"]
mod carried;
#[path = "ui/controls/check_box.rs"]
mod check_box;
mod classic_menu;
#[path = "ui/primitives/item_click.rs"]
mod click;
#[path = "ui/controls/column_chooser.rs"]
mod column_chooser;
#[path = "ui/controls/column_header.rs"]
mod column_header;
#[path = "ui/controls/command_bar.rs"]
mod command_bar;
mod context_menu;
mod default_manager;
mod details;
mod details_pane;
mod dragdrop;
#[path = "ui/controls/filter_list.rs"]
mod filter_list;
mod fluent;
#[path = "ui/controls/flyout.rs"]
mod flyout;
mod focus;
mod folder_views;
mod gallery;
#[path = "ui/controls/group_header.rs"]
mod group_header;
mod home;
#[path = "ui/primitives/icons.rs"]
mod icons;
#[path = "ui/controls/info.rs"]
mod info;
#[path = "ui/controls/inline_editor.rs"]
mod inline_editor;
mod input;
#[path = "ui/primitives/item_icon.rs"]
mod item_icon;
#[path = "ui/controls/item_view.rs"]
mod item_view;
mod launch;
#[path = "ui/primitives/list_text.rs"]
mod list_text;
mod listing;
mod locale;
mod log;
mod marquee;
#[path = "ui/controls/menu.rs"]
mod menu;
mod motion;
mod namespace;
mod native_actions;
#[path = "ui/primitives/native_view.rs"]
mod native_view;
mod network;
mod page;
#[path = "ui/controls/pane_message.rs"]
mod pane_message;
mod places_cache;
mod places_tree;
mod prefs;
mod preview;
#[path = "ui/controls/progress_ring.rs"]
mod progress_ring;
#[path = "ui/primitives/scroll_focus.rs"]
mod scroll_focus;
#[path = "ui/controls/scrollbar.rs"]
mod scrollbar;
mod search;
#[path = "ui/primitives/selection.rs"]
mod selection;
#[path = "ui/controls/settings.rs"]
mod settings;
mod settings_page;
mod setup;
mod shell;
mod shell_icons;
#[path = "ui/controls/splitter.rs"]
mod splitter;
#[path = "ui/controls/status.rs"]
mod status;
#[path = "ui/controls/tab_view.rs"]
mod tab_view;
mod tabs;
mod text_mode;
#[path = "ui/primitives/theme_glyph.rs"]
mod theme_glyph;
#[path = "ui/controls/tooltip.rs"]
mod tooltip;
#[path = "ui/controls/tree_view.rs"]
mod tree_view;
#[path = "ui/primitives/typeahead.rs"]
mod typeahead;
mod update;
mod view;
#[path = "ui/controls/virtual_panel.rs"]
mod virtual_panel;
mod volumes;
mod watch;
#[path = "ui/primitives/window_cache.rs"]
mod window_cache;
mod windows_ui;

use std::rc::Rc;

use gpui::{Application, Window};
use gpui_windows::WindowsPlatform;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Windows reports shifted digits as layout-specific characters. Use the
/// same keyboard mapper for number-row bindings as GPUI uses for input.
fn numeric_binding(
    cx: &gpui::App,
    key: &'static str,
    action: impl gpui::Action,
    context: Option<&str>,
) -> gpui::KeyBinding {
    let predicate = context.map(|s| {
        gpui::KeyBindingContextPredicate::parse(s)
            .expect("valid shortcut context")
            .into()
    });
    gpui::KeyBinding::load(key, Box::new(action), predicate, true, None, cx)
        .expect("valid number-row shortcut")
}

fn bind_keys(cx: &mut gpui::App) {
    input::bind_keys(cx);
    tabs::bind_keys(cx);
    view::bind_keys(cx);
}

fn main() -> std::io::Result<()> {
    // The host of a preview has no window for a screenshot driver to capture,
    // and too few rights to report to one.
    if let Some(pipes) = launch::preview_host(std::env::args_os().skip(1)) {
        return shell::preview::worker::run(pipes);
    }
    log::start();
    shell::capture::ready()?;
    locale::init();
    use launch::{
        Action,
        relay::{self, Pending, Startup},
    };
    let args = std::env::args_os().skip(1);
    let (initial, selected, activate, sign_in) = match launch::parse(args)? {
        Action::Browse {
            initial,
            selected,
            activate,
        } => (initial, selected, activate, false),
        Action::DefaultManager => (None, None, true, true),
        Action::Explorer(target) => return launch::open_in_windows(target),
        Action::Restore => return default_manager::restore_from_command_line(),
        Action::Uninstall => return default_manager::uninstall(),
        Action::Setup(step) => std::process::exit(step.run()),
    };
    let listener = match relay::startup(initial.as_deref(), selected.as_deref(), activate, sign_in)
    {
        Startup::Forwarded => return Ok(()),
        Startup::Separate => None,
        Startup::Listen(listener) => {
            default_manager::resume();
            Some(listener)
        }
    };

    let first = if sign_in {
        listener.as_ref().and_then(relay::Listener::wait)
    } else {
        Some(Pending::new(initial, selected))
    };
    if let Some(window) = first {
        // The folder that will be in view is read while the window is made.
        // Other restored tabs still wait for the user to visit them.
        let preferences = prefs::load();
        prefs::init(&preferences);
        let folder_sizes = prefs::FolderSizes(preferences.folder_sizes);
        let (automatic_updates, update_proxy) =
            (preferences.automatic_updates, preferences.update_proxy);
        let preferences = activate.then_some(preferences);
        let opening = window.prepare(preferences.as_ref());
        let home = window.shows_home(preferences.as_ref());
        run_application(home, move |cx| {
            cx.set_global(folder_sizes);
            window
                .open(preferences, opening, cx)
                .expect("failed to open the RSExplorer window");
            if let Some(listener) = listener {
                listener.run(cx);
                update::start(automatic_updates, update_proxy, cx);
            }
        })?;
        if activate {
            prefs::flush();
        }
    }
    Ok(())
}

/// The Windows platform releases its own OLE reference before GPUI
/// drops application globals. Keep the UI apartment alive around both.
fn run_application(home: bool, open: impl FnOnce(&mut gpui::App) + 'static) -> std::io::Result<()> {
    let _apartment = shell::Apartment::ole().map_err(std::io::Error::other)?;
    let start_catalog = app::Catalog::prepare(home);
    let platform = WindowsPlatform::new(false).map_err(|e| std::io::Error::other(e.to_string()))?;
    Application::with_platform(Rc::new(platform)).run(move |cx| {
        bind_keys(cx);
        cx.on_keyboard_layout_change(|cx| {
            cx.clear_key_bindings();
            bind_keys(cx);
        })
        .detach();
        windows_ui::init(cx);
        start_catalog(cx);
        open(cx);
    });
    Ok(())
}

pub(crate) fn owner_hwnd(window: &Window) -> Option<isize> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}
