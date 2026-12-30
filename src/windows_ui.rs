mod menu_theme;
mod settings;
use settings::refresh as refresh_system_effects;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use gpui::{
    App, AppContext, Bounds, Context, Global, Pixels, Result, TitlebarOptions, Window,
    WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowId, WindowOptions, point, px,
    size,
};
use windows::Win32::{
    Foundation::{HWND, WPARAM},
    Graphics::Dwm::{
        DWM_SYSTEMBACKDROP_TYPE, DWMSBT_TABBEDWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
        DwmGetWindowAttribute, DwmIsCompositionEnabled,
    },
    UI::WindowsAndMessaging::{
        GA_ROOT, GWL_EXSTYLE, GetAncestor, GetForegroundWindow, GetWindowLongW, IsZoomed,
        SW_MAXIMIZE, SW_RESTORE, SendMessageW, ShowWindowAsync, UIS_INITIALIZE, UIS_SET,
        UISF_HIDEFOCUS, WINDOW_EX_STYLE, WM_CHANGEUISTATE, WM_QUERYUISTATE,
        WS_EX_NOREDIRECTIONBITMAP,
    },
};

use crate::{app_icon::WindowIcons, owner_hwnd, tabs::Workspace};

#[derive(Default)]
struct WindowChrome {
    supported_windows: HashSet<WindowId>,
    icons: HashMap<WindowId, WindowIcons>,
    settings: settings::Settings,
    idle_release: Option<gpui::Task<()>>,
    show_scrollbars: bool,
    effects_enabled: bool,
    resource_error: bool,
}

impl Global for WindowChrome {}

/// Several controls may observe the same failed load in one frame. Show one
/// native error even when the window's own artwork cannot be rendered.
/// Says what failed in a box over the window it happened in, as Explorer does.
pub(crate) fn report_error(
    window: &Window,
    title: gpui::SharedString,
    error: String,
    cx: &mut App,
) {
    if error.is_empty() {
        return;
    }
    let owner = owner_hwnd(window);
    cx.spawn(async move |_| {
        let _ = crate::app::work::on_worker("rsexplorer-error", move || {
            crate::shell::confirm::report(owner, &title, &error)
        })
        .await;
    })
    .detach();
}

pub(crate) fn resource_error(window: &Window, cx: &mut App, error: &str) {
    use windows::{
        Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
        core::w,
    };
    if std::mem::replace(&mut cx.global_mut::<WindowChrome>().resource_error, true) {
        return;
    }
    eprintln!("Missing or invalid required Windows artwork: {error}");
    let owner = owner_hwnd(window);
    cx.spawn(async move |cx| {
        let _ = crate::app::work::on_worker("rsexplorer-resource-error", move || unsafe {
            MessageBoxW(
                owner.map(|handle| HWND(handle as _)),
                &windows::core::HSTRING::from(crate::locale::tr(
                    crate::locale::Text::MissingResource,
                )),
                w!("RSExplorer"),
                MB_OK | MB_ICONERROR,
            );
        })
        .await;
        cx.update(|cx| cx.quit());
    })
    .detach();
}

pub(crate) fn init(cx: &mut App) {
    menu_theme::follow_system();
    crate::fluent::Theme::refresh_accent();
    let settings = settings::Settings::listen(cx);
    cx.set_global(WindowChrome {
        settings,
        ..Default::default()
    });
    refresh_system_effects(cx);
    // Withdraw WinRT event subscriptions while the dispatcher and the
    // apartment that created them are still alive. Settings::drop handles
    // every subscription, including partial registration at startup.
    cx.on_app_quit(|cx| {
        cx.global_mut::<WindowChrome>().settings = settings::Settings::default();
        std::future::ready(())
    })
    .detach();
    cx.on_window_closed(|cx, id| {
        let state = cx.global_mut::<WindowChrome>();
        state.supported_windows.remove(&id);
        state.icons.remove(&id);
        if cx.windows().is_empty() {
            crate::launch::relay::finish_first(cx);
            // Defer until the closing Window and its renderer are gone.
            cx.defer(|cx| {
                if cx.windows().is_empty() {
                    crate::window_cache::clear(cx);
                    release_idle_memory(cx);
                }
            });
        }
    })
    .detach();
}

// Let outstanding reads and watchers unwind first. Win+E uses the same
// dispatcher even when no window needs a graphics device.
fn release_idle_memory(cx: &mut App) {
    use windows::Win32::System::{
        Memory::{HeapOptimizeResources, HeapSetInformation},
        SystemServices::{
            HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
        },
    };
    let release = cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(std::time::Duration::from_millis(500))
            .await;
        let idle = cx.update(|cx| {
            (cx.windows().is_empty() && cx.graphical_environment().is_some())
                .then(|| cx.request_windowing(gpui::WindowingRequest::Headless))
        });
        if let Some(detach) = idle {
            let _ = detach.await;
        }
        if cx.update(|cx| cx.windows().is_empty()) {
            let options = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
                Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION,
                Flags: 0,
            };
            // A null handle asks Windows to decommit unused heap pages
            // across the process. Live allocations are left untouched.
            let _ = unsafe {
                HeapSetInformation(
                    None,
                    HeapOptimizeResources,
                    Some((&raw const options).cast()),
                    std::mem::size_of_val(&options),
                )
            };
        }
    });
    cx.global_mut::<WindowChrome>().idle_release = Some(release);
}

pub(crate) async fn resume(cx: &mut gpui::AsyncApp) -> gpui::Result<()> {
    let attach = cx.update(|cx| {
        cx.graphical_environment().is_none().then(|| {
            cx.request_windowing(gpui::WindowingRequest::Windowed(
                gpui::GraphicalEnvironment::detect(),
            ))
        })
    });
    if let Some(attach) = attach {
        attach.await?;
    }
    Ok(())
}

pub(crate) fn open_workspace(
    cx: &mut App,
    initial: Option<PathBuf>,
    selected: Option<PathBuf>,
    preferences: Option<crate::prefs::Preferences>,
    restore_session: bool,
) -> Result<WindowHandle<Workspace>> {
    if let Some(place) = first_place(initial.as_deref(), preferences.as_ref(), restore_session) {
        let show_hidden = preferences
            .as_ref()
            .map_or_else(crate::listing::explorer_shows_hidden, |prefs| {
                prefs.show_hidden
            });
        crate::app::prepare_place(&place, show_hidden, None, cx);
    }
    build_window(cx, preferences.is_some(), None, |cx| {
        let workspace = Workspace::new(initial, preferences, restore_session, cx);
        if let Some(path) = selected {
            workspace.reveal_on_load(path, cx);
        }
        workspace
    })
}

/// The place a new window shows first. None while the welcome page stands before it.
pub(crate) fn first_place(
    initial: Option<&Path>,
    preferences: Option<&crate::prefs::Preferences>,
    restore_session: bool,
) -> Option<PathBuf> {
    if let Some(initial) = initial {
        return Some(initial.to_owned());
    }
    let saved = preferences.filter(|_| restore_session);
    if saved.is_some() && crate::prefs::welcome_due() {
        return None;
    }
    Some(
        saved
            .and_then(|prefs| {
                prefs
                    .tabs
                    .get(prefs.active_tab.min(prefs.tabs.len().saturating_sub(1)))
            })
            .cloned()
            .unwrap_or_else(|| crate::listing::HOME_PLACE.into()),
    )
}

// GPUI takes client sizes. Keep the frame inside the monitor work area even
// when scaling leaves less than the usual 1213 × 726.5 logical pixels.
fn initial_bounds(work_area: Bounds<Pixels>, source: Option<Bounds<Pixels>>) -> Bounds<Pixels> {
    let preferred = source.map_or(size(px(1213.), px(726.5)), |bounds| bounds.size);
    let available = size(
        (work_area.size.width - px(24.)).max(px(1.)),
        (work_area.size.height - px(16.)).max(px(1.)),
    );
    let dimensions = size(
        preferred.width.min(available.width),
        preferred.height.min(available.height),
    );
    let top_left = work_area.origin + point(px(12.), px(8.));
    let room = point(
        available.width - dimensions.width,
        available.height - dimensions.height,
    );
    let origin = source.map_or_else(
        || top_left + room * 0.5,
        |source| {
            let staggered = source.origin + point(px(24.), px(24.));
            let corner = top_left + room;
            point(
                if staggered.x > corner.x {
                    top_left.x
                } else {
                    staggered.x.max(top_left.x)
                },
                if staggered.y > corner.y {
                    top_left.y
                } else {
                    staggered.y.max(top_left.y)
                },
            )
        },
    );
    Bounds::new(origin, dimensions)
}

pub(crate) fn build_window(
    cx: &mut App,
    activate: bool,
    source: Option<&Window>,
    build: impl FnOnce(&mut Context<Workspace>) -> Workspace,
) -> Result<WindowHandle<Workspace>> {
    let display = source
        .and_then(|window| window.display(cx))
        .or_else(|| cx.primary_display());
    let window_bounds = display.as_ref().map(|display| {
        let source = source.map(|window| window.window_bounds().get_bounds());
        WindowBounds::Windowed(initial_bounds(display.visible_bounds(), source))
    });
    let opened = cx.open_window(
        WindowOptions {
            window_bounds,
            display_id: display.map(|display| display.id()),
            // Explorer keeps its tabs and address bar inside the caption. A transparent
            // title bar makes GPUI hand the whole frame to the tab strip, which supplies the
            // drag area, the resize edges, and the window buttons.
            titlebar: Some(TitlebarOptions {
                title: Some("RSExplorer".into()),
                appears_transparent: true,
                ..Default::default()
            }),
            window_min_size: Some(size(px(145.), px(235.))),
            focus: activate,
            ..Default::default()
        },
        |window, cx| {
            refresh_icons(window, cx);
            crate::icons::prepare_toolbar(window, cx);
            if let Some(hwnd) = workspace_hwnd(window) {
                // Foreground windows inherit Windows' input cues. A window
                // opened without activation has no keyboard interaction yet.
                let action = if activate { UIS_INITIALIZE } else { UIS_SET };
                let flags = WPARAM(((UISF_HIDEFOCUS << 16) | action) as usize);
                unsafe {
                    SendMessageW(hwnd, WM_CHANGEUISTATE, Some(flags), None);
                }
                crate::shell::capture::observe_input(hwnd);
            }
            crate::dragdrop::install(window, cx);
            if configure_backdrop(window) {
                cx.global_mut::<WindowChrome>()
                    .supported_windows
                    .insert(window.window_handle().window_id());
                refresh_system_effects(cx);
            }
            // Window managers can resize the HWND as soon as it becomes
            // visible, before GPUI installs its resize callback. Reconcile
            // the initial snapshot before laying out the first frame.
            if window.viewport_size() != window.bounds().size {
                window.bounds_changed(cx);
            }
            window
                .observe_window_appearance(|window, cx| {
                    refresh_system_effects(cx);
                    window.refresh();
                })
                .detach();
            cx.new(|cx: &mut Context<Workspace>| {
                cx.observe_window_activation(window, |workspace, window, cx| {
                    refresh_system_effects(cx);
                    if !window.is_window_active() {
                        workspace.cancel_tab_drag(cx);
                    }
                    cx.notify();
                })
                .detach();
                cx.observe_window_bounds(window, |_, window, cx| refresh_icons(window, cx))
                    .detach();
                cx.observe_window_display(window, |_, window, cx| refresh_icons(window, cx))
                    .detach();
                let mut made = build(cx);
                made.land_early(cx);
                made
            })
        },
    );
    crate::app::Opening::discard_unused(cx);
    let handle = opened?;

    // Each uninterrupted period without windows gets its own grace period.
    // A timer left over from a previous close must not cut it short.
    cx.global_mut::<WindowChrome>().idle_release = None;
    // App::activate is a no-op on Windows. A window opened for another process
    // (a relayed folder or Win+E) must bring itself forward explicitly, or it
    // appears behind the app that was in front.
    if activate {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
    }
    Ok(handle)
}

/// The window of ours that is on top at a point of the screen. Pictures that take no input, such
/// as the one the pointer may be carrying, are not in the way.
pub(crate) fn workspace_at(
    at: windows::Win32::Foundation::POINT,
    current: &Window,
    cx: &mut App,
) -> Option<WindowHandle<Workspace>> {
    use windows::Win32::{
        Foundation::RECT,
        Graphics::Dwm::DWMWA_CLOAKED,
        UI::WindowsAndMessaging::{
            GW_HWNDNEXT, GetTopWindow, GetWindow, GetWindowLongW, GetWindowRect, IsIconic,
            IsWindowVisible, WS_EX_TRANSPARENT,
        },
    };
    let top = unsafe { GetTopWindow(None) }.ok()?;
    let found = std::iter::successors(Some(top), |&next| {
        unsafe { GetWindow(next, GW_HWNDNEXT) }.ok()
    })
    .find(|&window| unsafe {
        let mut bounds = RECT::default();
        let mut cloaked = 0u32;
        let through = GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT.0 != 0;
        IsWindowVisible(window).as_bool()
            && !IsIconic(window).as_bool()
            && !through
            && GetWindowRect(window, &mut bounds).is_ok()
            && (bounds.left..bounds.right).contains(&at.x)
            && (bounds.top..bounds.bottom).contains(&at.y)
            && (DwmGetWindowAttribute(
                window,
                DWMWA_CLOAKED,
                (&raw mut cloaked).cast(),
                std::mem::size_of::<u32>() as u32,
            )
            .is_err()
                || cloaked == 0)
    })?;
    let found = found.0 as isize;
    if crate::owner_hwnd(current) == Some(found) {
        return current.window_handle().downcast::<Workspace>();
    }
    cx.windows()
        .into_iter()
        .filter_map(|handle| handle.downcast::<Workspace>())
        .find(|handle| {
            let hwnd = handle.update(cx, |_, window, _| crate::owner_hwnd(window));
            hwnd.ok().flatten() == Some(found)
        })
}

pub(crate) fn new_window(initial: Option<PathBuf>, cx: &mut App) -> Result<()> {
    if let Some(result) = initial.as_deref().and_then(crate::launch::outside) {
        return Ok(result?);
    }
    let window = open_workspace(cx, initial, None, Some(crate::prefs::load()), false)?;
    let _ = window.update(cx, |workspace, _, cx| workspace.begin_at_place(cx));
    Ok(())
}

fn refresh_icons(window: &Window, cx: &mut App) {
    let Some(hwnd) = workspace_hwnd(window) else {
        return;
    };
    let id = window.window_handle().window_id();
    let previous = cx.global::<WindowChrome>().icons.get(&id);
    if let Some(pair) = WindowIcons::refresh(hwnd, previous) {
        cx.global_mut::<WindowChrome>().icons.insert(id, pair);
    }
}

fn workspace_hwnd(window: &Window) -> Option<HWND> {
    owner_hwnd(window).map(|hwnd| HWND(hwnd as *mut _))
}

/// Query once as a pane mounts. Subsequent movement belongs to that tab.
pub(crate) fn initial_focus_cues(window: &Window) -> bool {
    workspace_hwnd(window).is_some_and(|hwnd| {
        let state = unsafe { SendMessageW(hwnd, WM_QUERYUISTATE, None, None) };
        state.0 as u32 & UISF_HIDEFOCUS == 0
    })
}

/// Whether this window is the one the user is working in, as the platform sees it. The
/// caption dims its glyphs while it is not, the way Explorer's does.
pub(crate) fn is_foreground(window: &Window) -> bool {
    let Some(hwnd) = workspace_hwnd(window) else {
        return true;
    };
    let foreground = unsafe { GetForegroundWindow() };
    // Either side may be a child of the window the user actually sees, so compare roots.
    unsafe { GetAncestor(foreground, GA_ROOT) == GetAncestor(hwnd, GA_ROOT) }
}

/// How far, in points, Windows pushes a maximized window's top frame above
/// the screen: the resize frame plus its padded border at this window's DPI.
/// Explorer leaves its caption layout alone, so this much of it is hidden.
pub(crate) fn maximized_overhang(window: &Window) -> f32 {
    use windows::Win32::UI::{
        HiDpi::GetSystemMetricsForDpi,
        WindowsAndMessaging::{SM_CXPADDEDBORDER, SM_CYSIZEFRAME},
    };
    let scale = window.scale_factor();
    let dpi = (96. * scale).round() as u32;
    let pixels = unsafe {
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    };
    pixels.max(0) as f32 / scale
}

// Maximize and restore. GPUI's zoom only ever maximizes, so the caption needs its own
// toggle to answer a second press.
pub(crate) fn toggle_maximize(window: &Window) {
    if window.is_fullscreen() {
        window.toggle_fullscreen();
        return;
    }
    let Some(hwnd) = workspace_hwnd(window) else {
        return;
    };
    let command = if unsafe { IsZoomed(hwnd) }.as_bool() {
        SW_RESTORE
    } else {
        SW_MAXIMIZE
    };
    let _ = unsafe { ShowWindowAsync(hwnd, command) };
}

fn configure_backdrop(window: &Window) -> bool {
    let Some(hwnd) = workspace_hwnd(window).filter(|hwnd| composition_available(*hwnd)) else {
        return false;
    };
    // The comparison tools photograph the window through PrintWindow, which cannot see a
    // backdrop DWM composes behind the window: there the surface must be opaque, so the tools
    // set this and get the plain solid colours they compare pixel by pixel.
    if std::env::var_os("RSEXPLORER_OPAQUE").is_some() {
        window.set_background_appearance(WindowBackgroundAppearance::Opaque);
        return false;
    }
    // DWM composes the backdrop behind the window, so the surface must be allowed to be
    // transparent where nothing is painted. Explorer's tab strip is that place: it takes the
    // Mica tint, while the panes below are painted over it in solid colour.
    window.set_background_appearance(WindowBackgroundAppearance::MicaAltBackdrop);
    has_mica_alt(hwnd)
}

pub(crate) fn always_show_scrollbars(cx: &App) -> bool {
    cx.try_global::<WindowChrome>()
        .is_some_and(|state| state.show_scrollbars)
}

pub(crate) fn mica_alt_enabled(window: &Window, cx: &App) -> bool {
    let state = cx.global::<WindowChrome>();
    !window.is_fullscreen()
        && state.effects_enabled
        && state
            .supported_windows
            .contains(&window.window_handle().window_id())
}

fn composition_available(hwnd: HWND) -> bool {
    // GPUI uses this style on its alpha-capable DirectComposition swap-chain path.
    let ex_style = WINDOW_EX_STYLE(unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32);
    ex_style.contains(WS_EX_NOREDIRECTIONBITMAP)
        && unsafe { DwmIsCompositionEnabled() }.is_ok_and(|enabled| enabled.as_bool())
}

fn has_mica_alt(hwnd: HWND) -> bool {
    let mut backdrop = DWM_SYSTEMBACKDROP_TYPE::default();
    let result = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&mut backdrop as *mut DWM_SYSTEMBACKDROP_TYPE).cast(),
            std::mem::size_of_val(&backdrop) as u32,
        )
    };
    result.is_ok() && backdrop == DWMSBT_TABBEDWINDOW
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_place_to_read_ahead_is_the_one_that_will_be_in_view() {
        let folder = Path::new(r"C:\Projects");
        let home = Path::new(crate::listing::HOME_PLACE);
        let mut saved = crate::prefs::Preferences::default();
        saved.tabs = vec![home.into(), folder.into()];
        saved.active_tab = 1;
        let first = |initial, saved: &crate::prefs::Preferences, restore| {
            first_place(initial, Some(saved), restore).unwrap()
        };
        assert_eq!(first(Some(folder), &saved, false), folder);
        // Without a folder, a program that was started shows its tabs, and a new window Home.
        assert_eq!(first(None, &saved, true), folder);
        assert_eq!(first(None, &saved, false), home);
        saved.active_tab = 9;
        assert_eq!(first(None, &saved, true), folder);
        saved.tabs.clear();
        assert_eq!(first(None, &saved, true), home);
        assert_eq!(first_place(None, None, false).unwrap(), home);
    }

    #[test]
    fn opens_inside_small_or_offset_work_areas() {
        for (x, y, width, height) in [(0., 0., 1024., 540.), (-1920., 48., 1920., 1032.)] {
            let area = Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
            let first = initial_bounds(area, None);
            let next = initial_bounds(area, Some(first));
            for bounds in [first, next] {
                assert!(bounds.left() >= area.left());
                assert!(bounds.top() >= area.top());
                assert!(bounds.right() <= area.right());
                assert!(bounds.bottom() <= area.bottom());
            }
            if width > 1300. {
                assert_eq!(next.origin.x, first.origin.x + px(24.));
            }
        }
    }
}
