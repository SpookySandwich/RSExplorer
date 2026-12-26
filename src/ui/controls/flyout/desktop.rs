//! A menu lives in monitor coordinates. Use the existing render surface when
//! all its panels fit. An owned, non-activating window can carry the same
//! tree beyond a restored window's client area without changing selection.
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use futures_channel::oneshot;
use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, Context, Deferred, FocusHandle, InteractiveElement,
    IntoElement, ParentElement, Pixels, PlatformInput, Point, Render, Size, Styled, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, deferred, div, point, px,
    size,
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
    Graphics::Gdi::{
        ClientToScreen, CombineRgn, CreateRectRgn, DeleteObject, GetMonitorInfoW,
        MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, RGN_ERROR, RGN_OR, SetWindowRgn,
    },
    UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWL_STYLE, GWLP_HWNDPARENT, GetClientRect, GetWindowLongW, GetWindowRect,
        HWND_NOTOPMOST, PostMessageW, SIZE_RESTORED, SWP_FRAMECHANGED, SWP_NOACTIVATE,
        SWP_NOZORDER, SWP_SHOWWINDOW, SendMessageW, SetWindowLongPtrW, SetWindowLongW,
        SetWindowPos, WM_DPICHANGED, WM_MOUSEMOVE, WM_SIZE, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
    },
};

use super::{Placement, placement::position};

type Draw = dyn Fn(&mut Window, &mut App) -> Option<Deferred>;

/// The room a window of its own leaves for a menu's shadow, as Windows leaves it.
const SHADOW_SIDE: f32 = 10.;
const SHADOW_TOP: f32 = 2.;
const SHADOW_FOOT: f32 = 18.;

struct Surface {
    state: Weak<State>,
    draw: Rc<Draw>,
}
impl Render for Surface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let menu = self.state.upgrade().and_then(|_| (self.draw)(window, cx));
        div().relative().size_full().children(menu)
    }
}

/// One projection per draw, shared by the root and all open submenus.
#[derive(Clone)]
pub(super) struct Projection {
    pub(super) screen: Size<Pixels>,
    pub(super) owner: Point<Pixels>,
    pub(super) client: Size<Pixels>,
    pub(super) offset: Point<Pixels>,
    pub(super) was_inline: bool,
    state: Weak<State>,
}

impl Projection {
    pub(super) fn record(&self, root: Bounds<Pixels>, children: &[Bounds<Pixels>], badges: bool) {
        let Some(state) = self.state.upgrade() else {
            return;
        };
        let mut regions = state.regions.borrow_mut();
        regions.clear();
        regions.push(Region::Menu(root));
        regions.extend(children.iter().copied().map(Region::Menu));
        state.measuring.set(badges);
    }

    /// The row's prepaint supplies the final rectangle, including offsets
    /// for scrolling and a toolbar docked at either edge.
    pub(super) fn badge(&self, bounds: Bounds<Pixels>) {
        if let Some(state) = self.state.upgrade() {
            state.regions.borrow_mut().push(Region::Badge(bounds));
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Region {
    Menu(Bounds<Pixels>),
    Badge(Bounds<Pixels>),
}
impl Region {
    fn bounds(self) -> Bounds<Pixels> {
        match self {
            Self::Menu(b) | Self::Badge(b) => b,
        }
    }

    /// With what is drawn round it.
    fn extent(self) -> Bounds<Pixels> {
        match self {
            Self::Menu(b) => Bounds::from_corners(
                point(b.left() - px(SHADOW_SIDE), b.top() - px(SHADOW_TOP)),
                point(b.right() + px(SHADOW_SIDE), b.bottom() + px(SHADOW_FOOT)),
            ),
            Self::Badge(b) => b,
        }
    }
}

struct State {
    parent: isize,
    area: RECT,
    scale: f32,
    owner: Point<Pixels>,
    client: Size<Pixels>,
    screen: Size<Pixels>,
    regions: RefCell<Vec<Region>>,
    shown: RefCell<Vec<Region>>,
    measuring: Cell<bool>,
    was_inline: Cell<bool>,
    current: Cell<Option<Bounds<Pixels>>>,
    child: Cell<Option<AnyWindowHandle>>,
    opening: Cell<bool>,
    fallback: Cell<bool>,
    _close: RefCell<Option<oneshot::Sender<()>>>,
    focus: FocusHandle,
}

/// Made when a flyout opens and dropped when it closes, with the window it may have.
#[derive(Clone)]
pub(crate) struct Desktop {
    pub(crate) owner: AnyWindowHandle,
    state: Option<Rc<State>>,
}

fn client_origin(parent: isize) -> Option<POINT> {
    let mut origin = POINT::default();
    unsafe { ClientToScreen(HWND(parent as _), &mut origin) }
        .as_bool()
        .then_some(origin)
}

/// GPUI rounds edges on the physical pixel grid. Reconstructing width
/// from an intersection can lose an ulp at 125%, forcing a separate window
/// even for a panel with ample room on every side.
fn contains_panel(client: Bounds<Pixels>, panel: Bounds<Pixels>, scale: f32) -> bool {
    let edge = |value: Pixels| (f32::from(value) * scale).round();
    edge(client.left()) <= edge(panel.left())
        && edge(panel.right()) <= edge(client.right())
        && edge(client.top()) <= edge(panel.top())
        && edge(panel.bottom()) <= edge(client.bottom())
}

impl Desktop {
    pub(crate) fn new(window: &Window, at: Point<Pixels>, confine: bool, cx: &mut App) -> Self {
        Self {
            owner: window.window_handle(),
            state: State::new(window, at, cx).map(|mut state| {
                if confine {
                    state.owner = Point::default();
                    state.screen = window.viewport_size();
                }
                Rc::new(state)
            }),
        }
    }
    pub(super) fn projection(&self) -> Option<Projection> {
        let state = self.state.as_ref().filter(|s| !s.fallback.get())?;
        Some(Projection {
            screen: state.screen,
            owner: state.owner,
            client: state.client,
            offset: state.current.get().map_or(state.owner, |r| r.origin),
            state: Rc::downgrade(state),
            was_inline: state.was_inline.get() && state.current.get().is_some(),
        })
    }
    /// The room for a flyout: the screen, or its window where it cannot leave that.
    pub(crate) fn room(&self, window: &Window) -> Size<Pixels> {
        self.projection()
            .map_or_else(|| window.viewport_size(), |p| p.screen)
    }

    /// Places a panel that is not a [`super::Menu`]. The anchor is in the coordinates of the
    /// window that owns it, and the answer in those of the window that draws it.
    pub(crate) fn spot(
        &self,
        window: &Window,
        mut anchor: Bounds<Pixels>,
        size: Size<Pixels>,
        placement: Placement,
    ) -> Bounds<Pixels> {
        let Some(projection) = self.projection() else {
            return position(anchor, size, window.viewport_size(), placement);
        };
        anchor.origin += projection.owner;
        let bounds = position(anchor, size, projection.screen, placement);
        projection.record(bounds, &[], false);
        Bounds::new(bounds.origin - projection.offset, size)
    }

    /// Whether the flyout may leave its window at all.
    pub(crate) fn leaves(&self) -> bool {
        self.projection()
            .is_some_and(|p| p.owner != Point::default() || p.screen != p.client)
    }

    /// Whether the flyout has left this window for one of its own.
    pub(crate) fn away(&self, window: &Window) -> bool {
        window.window_handle() == self.owner && self.detached()
    }

    /// Keeps a flyout in its window while it fits there, and moves it to one of its own when it
    /// does not. Its window then keeps only the `proxy`.
    pub(crate) fn settle(
        &self,
        content: Deferred,
        window: &Window,
        cx: &mut App,
        hovering: bool,
        draw: impl Fn(&mut Window, &mut App) -> Option<Deferred> + 'static,
        proxy: impl FnOnce(&mut App) -> Deferred,
    ) -> Deferred {
        self.place(window, cx, hovering, draw);
        if self.away(window) {
            proxy(cx)
        } else {
            content
        }
    }

    /// Draws again what is in the flyout's own window.
    pub(crate) fn redraw(&self, cx: &mut App) {
        if let Some(child) = self.state.as_ref().and_then(|state| state.child.get()) {
            cx.defer(move |cx| {
                let _ = child.update(cx, |_, w, _| w.refresh());
            });
        }
    }

    /// What is left in the owner of a list that never had the keyboard: it hears a press
    /// outside.
    pub(crate) fn watch(
        &self,
        cx: &mut App,
        outside: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Deferred {
        self.redraw(cx);
        deferred(
            div()
                .id("list-watch")
                .absolute()
                .size(px(0.))
                .on_mouse_down_out(move |_, w, cx| outside(w, cx)),
        )
    }

    pub(crate) fn key_target<'a>(
        &'a self,
        window: &Window,
        focus: &'a FocusHandle,
    ) -> &'a FocusHandle {
        match &self.state {
            Some(state) if window.window_handle() != self.owner => &state.focus,
            _ => focus,
        }
    }

    /// A real popup never takes focus from the file list's window. Keep its
    /// key context there, including during creation of the owned surface.
    pub(crate) fn proxy(
        &self,
        focus: &FocusHandle,
        keys: &'static str,
        cx: &mut App,
        dismiss: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Deferred {
        let state = self.state.as_ref().expect("a detached menu has a desktop");
        self.redraw(cx);
        let weak = Rc::downgrade(state);
        deferred(
            div()
                .id("menu-keys")
                .absolute()
                .size(px(0.))
                .child(crate::native_view::cover("menu-over", 0., true))
                .key_context(keys)
                .track_focus(focus)
                .on_key_down(move |event, _, cx| {
                    let Some(state) = weak.upgrade() else { return };
                    let modifiers = event.keystroke.modifiers;
                    if modifiers.control || modifiers.alt || modifiers.platform {
                        return;
                    }
                    cx.stop_propagation();
                    let event = event.clone();
                    cx.defer(move |cx| {
                        if let Some(child) = state.child.get() {
                            let _ = child.update(cx, |_, child, cx| {
                                child.dispatch_event(PlatformInput::KeyDown(event), cx)
                            });
                        }
                    });
                })
                .on_mouse_down_out(move |_, w, cx| dismiss(w, cx)),
        )
    }

    pub(crate) fn detached(&self) -> bool {
        self.state
            .as_ref()
            .is_some_and(|s| s.opening.get() || s.child.get().is_some())
    }

    pub(crate) fn place(
        &self,
        window: &Window,
        cx: &mut App,
        hovering: bool,
        draw: impl Fn(&mut Window, &mut App) -> Option<Deferred> + 'static,
    ) {
        let Some(state) = self.state.as_ref().filter(|s| !s.fallback.get()) else {
            return;
        };
        // Only access hints need a second layout pass. They are measured
        // during row prepaint. A callback after that draw can size the native
        // surface to the actual rectangles without padding every mouse menu.
        if state.measuring.replace(false) {
            let weak = Rc::downgrade(state);
            let owner = self.owner;
            let handle = window.window_handle();
            cx.defer(move |cx| {
                let Some(state) = weak.upgrade() else { return };
                let desktop = Desktop {
                    owner,
                    state: Some(state),
                };
                let _ = handle.update(cx, |_, w, cx| {
                    desktop.place_measured(w, cx, hovering, draw);
                    if handle == owner && desktop.detached() {
                        w.refresh();
                    }
                });
            });
        } else {
            self.place_measured(window, cx, hovering, draw);
        }
    }

    fn place_measured(
        &self,
        window: &Window,
        cx: &mut App,
        hovering: bool,
        draw: impl Fn(&mut Window, &mut App) -> Option<Deferred> + 'static,
    ) {
        let Some(state) = self.state.as_ref().filter(|s| !s.fallback.get()) else {
            return;
        };
        let whole = |part: fn(Region) -> Bounds<Pixels>| {
            let regions = state.regions.borrow();
            regions.iter().copied().map(part).reduce(|a, b| a.union(&b))
        };
        let (Some(panels), Some(bounds)) = (whole(Region::bounds), whole(Region::extent)) else {
            return;
        };
        if window.window_handle() == self.owner {
            let client = Bounds::new(state.owner, window.viewport_size());
            if contains_panel(client, panels, state.scale) {
                state.was_inline.set(true);
                return;
            }
            if self.detached() {
                return;
            }
            let pointer = hovering.then(|| window.mouse_position() + state.owner - bounds.origin);
            state.opening.set(true);
            let weak = Rc::downgrade(state);
            let display_id = window.display(cx).map(|d| d.id());
            let owner = self.owner;
            cx.defer(move |cx| {
                let Some(state) = weak.upgrade() else { return };
                let success = state.open(display_id, bounds, Rc::new(draw), cx);
                state.opening.set(false);
                if success {
                    // Win32 runs deferred size notifications when the new
                    // surface is attached. Queue the owner's last real move
                    // after them so the first hit test uses its final bounds.
                    if let (Some(child), Some(position)) = (state.child.get(), pointer) {
                        let _ = child.update(cx, |_, w, _| {
                            if let Some(handle) = crate::owner_hwnd(w) {
                                let device =
                                    |p: Pixels| (f32::from(p) * state.scale).round() as i32;
                                let packed =
                                    (device(position.y) << 16) | (device(position.x) & 0xffff);
                                unsafe {
                                    let _ = PostMessageW(
                                        Some(HWND(handle as _)),
                                        WM_MOUSEMOVE,
                                        WPARAM(0),
                                        LPARAM(packed as isize),
                                    );
                                }
                            }
                        });
                    }
                } else {
                    state.fallback.set(true);
                    state.current.set(None);
                    let _ = owner.update(cx, |_, w, _| w.refresh());
                }
            });
        } else if state.current.get() != Some(bounds)
            || *state.regions.borrow() != *state.shown.borrow()
        {
            let weak = Rc::downgrade(state);
            cx.defer(move |cx| {
                if let Some(state) = weak.upgrade()
                    && let Some(child) = state.child.get()
                {
                    let _ = child.update(cx, |_, w, _| {
                        if let Some(h) = crate::owner_hwnd(w) {
                            state.position(HWND(h as _), bounds, false);
                            w.refresh();
                        }
                    });
                }
            });
        }
    }

    pub(crate) fn dispatch<A: 'static, F: Fn(A, &mut Window, &mut App) + 'static>(
        &self,
        choose: F,
    ) -> impl Fn(A, &mut Window, &mut App) + use<A, F> {
        let owner = self.owner;
        let choose = Rc::new(choose);
        move |result, window, cx| {
            if window.window_handle() == owner {
                choose(result, window, cx);
            } else {
                let choose = choose.clone();
                cx.defer(move |cx| {
                    let _ = owner.update(cx, |_, w, cx| choose(result, w, cx));
                });
            }
        }
    }
}

impl State {
    fn new(window: &Window, at: Point<Pixels>, cx: &mut App) -> Option<Self> {
        let parent = crate::owner_hwnd(window)?;
        let origin = client_origin(parent)?;
        let scale = window.scale_factor();
        let at = POINT {
            x: origin.x + (f32::from(at.x) * scale).round() as i32,
            y: origin.y + (f32::from(at.y) * scale).round() as i32,
        };
        let monitor = unsafe { MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            return None;
        }
        let area = info.rcWork;
        let logical = |device: i32| px(device as f32 / scale);
        let owner = point(logical(origin.x - area.left), logical(origin.y - area.top));
        let screen = size(
            logical(area.right - area.left),
            logical(area.bottom - area.top),
        );
        if screen.width <= px(0.) || screen.height <= px(0.) {
            return None;
        }
        Some(Self {
            parent,
            area,
            scale,
            owner,
            client: window.viewport_size(),
            screen,
            regions: RefCell::default(),
            measuring: Cell::default(),
            shown: RefCell::default(),
            was_inline: Cell::default(),
            current: Cell::default(),
            child: Cell::default(),
            opening: Cell::default(),
            fallback: Cell::default(),
            _close: RefCell::default(),
            focus: cx.focus_handle(),
        })
    }

    /// Limit both painting and hit testing to the union of the visible
    /// panels and their shadows. The bounding rectangle of a cascade contains
    /// parts of the underlying file pane that must still receive input.
    fn apply_shape(&self, handle: HWND, bounds: Bounds<Pixels>) {
        let regions = self.regions.borrow().clone();
        let device = |p: Pixels| (f32::from(p) * self.scale).round() as i32;
        let left = device(bounds.left());
        let top = device(bounds.top());
        unsafe {
            let region = CreateRectRgn(0, 0, 0, 0);
            if region.0.is_null() {
                return;
            }
            let mut ok = true;
            for shape in &regions {
                let part = shape.extent();
                let part = CreateRectRgn(
                    device(part.left()) - left,
                    device(part.top()) - top,
                    device(part.right()) - left,
                    device(part.bottom()) - top,
                );
                if part.0.is_null() {
                    ok = false;
                    break;
                }
                ok = CombineRgn(Some(region), Some(region), Some(part), RGN_OR) != RGN_ERROR;
                let _ = DeleteObject(part.into());
                if !ok {
                    break;
                }
            }
            // User32 assumes ownership only on a successful call.
            if !ok || SetWindowRgn(handle, Some(region), true) == 0 {
                let _ = DeleteObject(region.into());
            }
        }
        self.shown.replace(regions);
    }

    fn position(&self, hwnd: HWND, bounds: Bounds<Pixels>, first: bool) -> bool {
        let device = |n: Pixels| (f32::from(n) * self.scale).round() as i32;
        let x = device(bounds.left());
        let y = device(bounds.top());
        let flags = SWP_NOACTIVATE
            | if first {
                SWP_FRAMECHANGED | SWP_SHOWWINDOW
            } else {
                SWP_NOZORDER
            };
        self.current.set(Some(bounds));
        self.apply_shape(hwnd, bounds);
        unsafe {
            SetWindowPos(
                hwnd,
                first.then_some(HWND_NOTOPMOST),
                self.area.left + x,
                self.area.top + y,
                device(bounds.right()) - x,
                device(bounds.bottom()) - y,
                flags,
            )
        }
        .is_ok()
    }

    // The body, its clipping region and the transferred pointer were measured
    // in the owner's coordinate system. A new top-level surface can start on
    // a display with a different scale. Adopt the owner's DPI before GPUI's
    // first layout, keeping the screen rectangle we have already positioned.
    fn inherit_scale(&self, hwnd: HWND, window: &mut Window, cx: &mut App) -> bool {
        // SetWindowPos can itself trigger a monitor transition. Read back the
        // platform state before deciding whether we need a DPI transition.
        window.bounds_changed(cx);
        if window.scale_factor() == self.scale {
            return true;
        }
        let dpi = (self.scale * 96.).round() as usize;
        let mut rect = RECT::default();
        // This is our newly created window, on this thread. The suggested
        // bounds remain valid for the duration of the synchronous call.
        unsafe {
            if GetWindowRect(hwnd, &mut rect).is_err() {
                return false;
            }
            SendMessageW(
                hwnd,
                WM_DPICHANGED,
                Some(WPARAM(dpi | (dpi << 16))),
                Some(LPARAM(std::ptr::from_ref(&rect) as isize)),
            );
            // The physical bounds have not changed, so Windows can omit
            // WM_SIZE. GPUI derives logical bounds and the content mask from
            // that message, independently of the scale used to paint.
            if GetClientRect(hwnd, &mut rect).is_err() {
                return false;
            }
            let (Ok(w), Ok(h)) = (u16::try_from(rect.right), u16::try_from(rect.bottom)) else {
                return false;
            };
            SendMessageW(
                hwnd,
                WM_SIZE,
                Some(WPARAM(SIZE_RESTORED as usize)),
                Some(LPARAM((w as isize) | ((h as isize) << 16))),
            );
        }
        window.bounds_changed(cx);
        window.scale_factor() == self.scale
    }

    fn open(
        self: &Rc<Self>,
        display_id: Option<gpui::DisplayId>,
        bounds: Bounds<Pixels>,
        draw: Rc<Draw>,
        cx: &mut App,
    ) -> bool {
        let origin = point(
            px(self.area.left as f32 / self.scale),
            px(self.area.top as f32 / self.scale),
        ) + bounds.origin;
        let mut placed = false;
        let result = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(origin, bounds.size))),
                kind: WindowKind::PopUp,
                focus: false,
                show: false,
                display_id,
                window_min_size: Some(size(px(1.), px(1.))),
                is_resizable: false,
                is_movable: false,
                is_minimizable: false,
                window_background: WindowBackgroundAppearance::Transparent,
                ..Default::default()
            },
            |window, cx| {
                if let Some(raw) = crate::owner_hwnd(window) {
                    let handle = HWND(raw as _);
                    unsafe {
                        let flags = GetWindowLongW(handle, GWL_EXSTYLE) as u32;
                        SetWindowLongW(
                            handle,
                            GWL_STYLE,
                            (WS_POPUP | WS_CLIPCHILDREN | WS_CLIPSIBLINGS).0 as i32,
                        );
                        SetWindowLongPtrW(handle, GWLP_HWNDPARENT, self.parent);
                        SetWindowLongW(
                            handle,
                            GWL_EXSTYLE,
                            (flags | WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) as i32,
                        );
                    }
                    placed = self.position(handle, bounds, true)
                        && self.inherit_scale(handle, window, cx);
                }
                window.focus(&self.focus, cx);
                cx.new(|_| Surface {
                    state: Rc::downgrade(self),
                    draw,
                })
            },
        );
        let Ok(handle) = result else { return false };
        if !placed {
            let _ = handle.update(cx, |_, w, _| w.remove_window());
            return false;
        }
        self.child.set(Some(handle.into()));
        // Dropping the menu also closes its native surface when the owning tab
        // disappears, even if no further frame is painted in the owner.
        let (close, closed) = oneshot::channel();
        *self._close.borrow_mut() = Some(close);
        cx.spawn(async move |cx| {
            let _ = closed.await;
            let _ = handle.update(cx, |_, w, _| w.remove_window());
        })
        .detach();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractional_panel_fits_until_its_last_physical_pixel_falls_outside() {
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let logical = |n: f32| px(n / scale);
            let client = Bounds::new(
                point(logical(-37.), logical(9.)),
                size(logical(1500.), logical(1066.)),
            );
            let mut panel = Bounds::new(
                point(logical(626.), logical(468.)),
                size(px(328.), px(469.)),
            );
            if scale <= 1.25 {
                assert!(contains_panel(client, panel, scale));
            }
            panel.origin.y = client.bottom() - panel.size.height + logical(0.2);
            assert!(contains_panel(client, panel, scale));
            panel.origin.y += logical(0.6);
            assert!(!contains_panel(client, panel, scale));
        }
    }
}
