//! A Windows child window shown as part of a view, for content that somebody
//! else draws.
//!
//! GPUI composes its picture without a surface that child windows could share,
//! so this one is layered and brings its own. It lies above everything GPUI
//! draws. Popups that reach over it say so with `cover`, and that part is cut
//! out of the window: the popup shows there and gets the pointer.
use gpui::{
    App, AsyncApp, Bounds, DispatchPhase, Div, ElementId, Global, IntoElement, MouseDownEvent,
    ParentElement, Pixels, Styled, WindowId, canvas, div,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
    sync::{
        Once,
        atomic::{AtomicU64, Ordering},
    },
};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{
            CombineRgn, CreateRectRgn, CreateRoundRectRgn, CreateSolidBrush, DeleteObject,
            FillRect, HDC, RGN_DIFF, SetWindowRgn,
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{AttachThreadInput, GetCurrentThreadId},
        },
        UI::{
            Input::KeyboardAndMouse::{EnableWindow, GetFocus, SetFocus},
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect,
                GetWindowLongPtrW, IsChild, KillTimer, LWA_ALPHA, MSG, PM_NOREMOVE, PeekMessageW,
                RegisterClassW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE,
                SWP_NOZORDER, SendMessageTimeoutW, SetLayeredWindowAttributes, SetTimer,
                SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_ERASEBKGND, WM_KILLFOCUS, WM_NULL,
                WM_TIMER, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_LAYERED,
            },
        },
    },
    core::{PCWSTR, w},
};

/// A popup's place in the window's own coordinates.
#[derive(Clone, Copy, PartialEq)]
struct Cover {
    bounds: Bounds<Pixels>,
    radius: f32,
    /// A menu, which is closed by a press anywhere else in the window.
    menu: bool,
}

/// The native views of one window and what lies over them.
#[derive(Default)]
struct Layer {
    covers: Vec<(u64, Cover)>,
    views: Vec<Weak<Frame>>,
}

#[derive(Default)]
struct Layers(HashMap<WindowId, Layer>);
impl Global for Layers {}

impl Layers {
    /// Changes what lies over a window's views, and the views with it.
    fn change(window: WindowId, cx: &mut App, change: impl FnOnce(&mut Layer)) {
        let layers = &mut crate::window_cache::get::<Self>(cx).0;
        let layer = layers.entry(window).or_default();
        change(layer);
        let views: Vec<_> = layer.views.iter().filter_map(Weak::upgrade).collect();
        let covers: Vec<_> = layer.covers.iter().map(|(_, cover)| *cover).collect();
        layer.views.retain(|view| view.strong_count() > 0);
        if layer.views.is_empty() && layer.covers.is_empty() {
            layers.remove(&window);
        }
        for view in views {
            view.cut(&covers);
        }
    }
}

/// Lives in a popup's element state. GPUI carries that along when it draws a
/// view again from the last frame without asking it anything, and drops it once
/// the popup is gone. The hole in a native view lasts exactly as long.
struct Mark {
    window: WindowId,
    key: u64,
    cover: Option<Cover>,
    app: AsyncApp,
}

impl Mark {
    fn new(window: WindowId, cx: &App) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self {
            window,
            key: NEXT.fetch_add(1, Ordering::Relaxed),
            cover: None,
            app: cx.to_async(),
        }
    }
}

impl Drop for Mark {
    fn drop(&mut self) {
        let (window, key) = (self.window, self.key);
        // GPUI drops this in the middle of a frame, when nothing can be reached.
        self.app
            .spawn(async move |cx| {
                cx.update(|cx| {
                    Layers::change(window, cx, |layer| {
                        layer.covers.retain(|(other, _)| *other != key);
                    });
                });
            })
            .detach();
    }
}

/// Marks the element it is put in as lying over any native view. The id tells
/// it from others that the same parent may show at the same time.
pub(crate) fn cover(id: impl Into<ElementId>, radius: f32, menu: bool) -> impl IntoElement {
    let id = id.into();
    canvas(
        move |bounds, window, cx| {
            let cover = Cover {
                bounds,
                radius,
                menu,
            };
            let handle = window.window_handle().window_id();
            window.with_global_id(id, |id, window| {
                window.with_element_state(id, |mark: Option<Mark>, _| {
                    let mut mark = mark.unwrap_or_else(|| Mark::new(handle, cx));
                    if mark.cover.replace(cover) != Some(cover) {
                        let key = mark.key;
                        cx.defer(move |cx| {
                            Layers::change(handle, cx, |layer| {
                                layer.covers.retain(|(other, _)| *other != key);
                                layer.covers.push((key, cover));
                            });
                        });
                    }
                    ((), mark)
                })
            });
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// A menu or list that may open over a native view.
#[track_caller]
pub(crate) fn over(panel: impl IntoElement, radius: f32) -> Div {
    let id = ElementId::CodeLocation(*std::panic::Location::caller());
    div().relative().child(panel).child(cover(id, radius, true))
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Place {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
}

impl Place {
    /// The device pixels GPUI fills for these bounds.
    fn new(bounds: Bounds<Pixels>, scale: f32) -> Self {
        let edge = |value: Pixels| (f32::from(value) * scale).round() as i32;
        let (left, top) = (edge(bounds.left()), edge(bounds.top()));
        Self {
            left,
            top,
            width: (edge(bounds.right()) - left).max(0),
            height: (edge(bounds.bottom()) - top).max(0),
        }
    }

    fn meets(self, other: Self) -> bool {
        self.left < other.left + other.width
            && other.left < self.left + self.width
            && self.top < other.top + other.height
            && other.top < self.top + self.height
    }
}

struct Frame {
    parent: HWND,
    window: HWND,
    place: Cell<Option<Place>>,
    scale: Cell<f32>,
    cut: RefCell<Vec<(Place, i32)>>,
    wanted: Cell<bool>,
    enabled: Cell<bool>,
    /// Told whenever the keyboard leaves the GPUI window.
    focus: async_channel::Sender<()>,
}

/// A place for one child window. Dropping it takes the window away.
pub(crate) struct NativeView(Rc<Frame>);

const CLASS: PCWSTR = w!("RSExplorerNativeView");
/// The process drawing into the window may still be finishing. Windows would
/// make us wait for it if we destroyed the window at once.
const LINGER: u32 = 4000;
/// How long a window may take to say that it is there, in milliseconds.
const ANSWER: u32 = 100;

impl NativeView {
    pub(crate) fn new(parent: isize, paper: u32, focus: async_channel::Sender<()>) -> Option<Self> {
        static REGISTER: Once = Once::new();
        let instance = unsafe { GetModuleHandleW(None) }.ok()?;
        REGISTER.call_once(|| {
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance.into(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            unsafe { RegisterClassW(&class) };
        });
        let parent = HWND(parent as _);
        let window = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED,
                CLASS,
                None,
                WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0,
                0,
                0,
                0,
                Some(parent),
                None,
                Some(instance.into()),
                None,
            )
        }
        .ok()?;
        let frame = Rc::new(Frame {
            parent,
            window,
            place: Cell::default(),
            scale: Cell::new(1.),
            cut: RefCell::default(),
            wanted: Cell::new(false),
            enabled: Cell::new(true),
            focus,
        });
        unsafe {
            let _ = SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA);
            SetWindowLongPtrW(window, GWLP_USERDATA, gdi(paper).0 as isize);
            // Removed again before the frame it points at goes away.
            let _ = SetWindowSubclass(
                parent,
                Some(watch),
                window.0 as usize,
                Rc::as_ptr(&frame) as usize,
            );
        }
        Some(Self(frame))
    }

    pub(crate) fn parent(&self) -> isize {
        self.0.parent.0 as isize
    }

    pub(crate) fn handle(&self) -> isize {
        self.0.window.0 as isize
    }

    /// The size in device pixels, once it has been laid out.
    pub(crate) fn size(&self) -> Option<(i32, i32)> {
        self.0.place.get().map(|place| (place.width, place.height))
    }

    pub(crate) fn show(&self, visible: bool) {
        if self.0.wanted.replace(visible) == visible {
            return;
        }
        if !visible {
            self.0.leave();
        }
        if !visible || self.0.place.get().is_some() {
            let command = if visible { SW_SHOWNA } else { SW_HIDE };
            let _ = unsafe { ShowWindow(self.0.window, command) };
        }
    }

    pub(crate) fn focused(&self) -> bool {
        self.0.focused()
    }

    /// Takes the keyboard back to the GPUI window.
    pub(crate) fn leave(&self) {
        self.0.leave();
    }

    /// Fills the element it is put in. `resized` hears the size in device pixels.
    pub(crate) fn element<F: Fn(i32, i32, &mut App) + 'static>(
        &self,
        resized: F,
    ) -> impl IntoElement + use<F> {
        let placed = Rc::downgrade(&self.0);
        let pressed = Rc::downgrade(&self.0);
        canvas(
            move |bounds, window, cx| {
                let scale = window.scale_factor();
                let id = window.window_handle().window_id();
                // Moving a window can send messages, which must not arrive while
                // GPUI draws.
                cx.defer(move |cx| {
                    let Some(frame) = placed.upgrade() else {
                        return;
                    };
                    let size = frame.put(bounds, scale);
                    Layers::change(id, cx, |layer| {
                        if !layer.views.iter().any(|view| view.ptr_eq(&placed)) {
                            layer.views.push(placed.clone());
                        }
                    });
                    if let Some((width, height)) = size {
                        resized(width, height, cx);
                    }
                });
            },
            move |_, _, window, _| {
                // A press never moves the focus between windows by itself.
                window.on_mouse_event(move |_: &MouseDownEvent, phase, _, _| {
                    if phase == DispatchPhase::Capture
                        && let Some(frame) = pressed.upgrade()
                    {
                        frame.reclaim();
                    }
                });
            },
        )
        .size_full()
    }
}

impl Frame {
    fn focused(&self) -> bool {
        // The two windows share their input state, whoever made them.
        let focus = unsafe { GetFocus() };
        focus == self.window || unsafe { IsChild(self.window, focus) }.as_bool()
    }

    fn leave(&self) {
        if self.focused() {
            self.take_back();
        }
    }

    /// Takes the keyboard back whoever has it. A handler may have given it to a
    /// window of its own that isn't in the view, as Excel does.
    fn reclaim(&self) {
        let focus = unsafe { GetFocus() };
        if !focus.is_invalid() && focus != self.parent {
            self.take_back();
        }
    }

    /// Windows tells the window that has the keyboard that it loses it, and
    /// waits for its answer. Somebody else's window may never give one.
    fn take_back(&self) {
        let focus = unsafe { GetFocus() };
        let flags = SMTO_ABORTIFHUNG | SMTO_BLOCK;
        let answers = unsafe {
            SendMessageTimeoutW(focus, WM_NULL, WPARAM(0), LPARAM(0), flags, ANSWER, None)
        };
        if answers.0 != 0 {
            let _ = unsafe { SetFocus(Some(self.parent)) };
            return;
        }
        let parent = self.parent.0 as isize;
        let ours = unsafe { GetCurrentThreadId() };
        std::thread::spawn(move || unsafe {
            // This thread has to share our keyboard to give it back to us.
            let _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE);
            let own = GetCurrentThreadId();
            if AttachThreadInput(own, ours, true).as_bool() {
                let _ = SetFocus(Some(HWND(parent as _)));
                let _ = AttachThreadInput(own, ours, false);
            }
        });
    }

    /// Returns the size if it has changed.
    fn put(&self, bounds: Bounds<Pixels>, scale: f32) -> Option<(i32, i32)> {
        self.scale.set(scale);
        let place = Place::new(bounds, scale);
        let before = self.place.replace(Some(place));
        if before != Some(place) {
            let flags = SWP_NOACTIVATE | SWP_NOZORDER;
            let Place {
                left,
                top,
                width,
                height,
            } = place;
            let _ = unsafe { SetWindowPos(self.window, None, left, top, width, height, flags) };
            if before.is_none() && self.wanted.get() {
                let _ = unsafe { ShowWindow(self.window, SW_SHOWNA) };
            }
            // The holes stay where the popups are, not where the view was.
            self.cut.take();
            self.trim(place, &[]);
        }
        let size = (place.width, place.height);
        (before.map(|before| (before.width, before.height)) != Some(size)).then_some(size)
    }

    /// Makes room for what lies over the view.
    fn cut(&self, covers: &[Cover]) {
        let Some(place) = self.place.get() else {
            return;
        };
        let scale = self.scale.get();
        // The press that closes a menu must reach the menu's own window.
        let enabled = !covers.iter().any(|cover| cover.menu);
        if self.enabled.replace(enabled) != enabled {
            let _ = unsafe { EnableWindow(self.window, enabled) };
        }

        let cut: Vec<_> = covers
            .iter()
            .map(|cover| {
                (
                    Place::new(cover.bounds, scale),
                    (cover.radius * 2. * scale).round() as i32,
                )
            })
            .filter(|(cover, _)| cover.meets(place))
            .collect();
        if *self.cut.borrow() != cut {
            self.trim(place, &cut);
            self.cut.replace(cut);
        }
    }

    fn trim(&self, place: Place, cut: &[(Place, i32)]) {
        unsafe {
            if cut.is_empty() {
                SetWindowRgn(self.window, None, true);
                return;
            }
            let region = CreateRectRgn(0, 0, place.width, place.height);
            for (cover, round) in cut {
                let (left, top) = (cover.left - place.left, cover.top - place.top);
                // GDI leaves out the last pixel of a rounded shape.
                let hole = CreateRoundRectRgn(
                    left,
                    top,
                    left + cover.width + 1,
                    top + cover.height + 1,
                    *round,
                    *round,
                );
                CombineRgn(Some(region), Some(region), Some(hole), RGN_DIFF);
                let _ = DeleteObject(hole.into());
            }
            // Windows owns the region from here on, unless it refused it.
            if SetWindowRgn(self.window, Some(region), true) == 0 {
                let _ = DeleteObject(region.into());
            }
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        self.leave();
        unsafe {
            let _ = RemoveWindowSubclass(self.parent, Some(watch), self.window.0 as usize);
            let _ = ShowWindow(self.window, SW_HIDE);
            if SetTimer(Some(self.window), 1, LINGER, None) == 0 {
                let _ = DestroyWindow(self.window);
            }
        }
    }
}

fn gdi(rgb: u32) -> COLORREF {
    COLORREF((rgb & 0xFF) << 16 | rgb & 0xFF00 | rgb >> 16 & 0xFF)
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match message {
            WM_ERASEBKGND => {
                let mut area = RECT::default();
                let _ = GetClientRect(window, &mut area);
                let paper = COLORREF(GetWindowLongPtrW(window, GWLP_USERDATA) as u32);
                let brush = CreateSolidBrush(paper);
                FillRect(HDC(wparam.0 as _), &area, brush);
                let _ = DeleteObject(brush.into());
                LRESULT(1)
            }
            WM_TIMER => {
                let _ = KillTimer(Some(window), wparam.0);
                let _ = DestroyWindow(window);
                LRESULT(0)
            }
            _ => DefWindowProcW(window, message, wparam, lparam),
        }
    }
}

unsafe extern "system" fn watch(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    frame: usize,
) -> LRESULT {
    if message == WM_KILLFOCUS {
        // The subclass is removed before its frame is freed, on this thread.
        let frame = unsafe { &*(frame as *const Frame) };
        let _ = frame.focus.try_send(());
    }
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    #[test]
    fn a_view_covers_the_pixels_gpui_fills() {
        let bounds = Bounds::new(point(px(985.3), px(136.)), size(px(407.4), px(732.)));
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let place = Place::new(bounds, scale);
            let edge = |value: f32| (value * scale).round() as i32;
            assert_eq!(place.left, edge(985.3));
            assert_eq!(place.left + place.width, edge(985.3 + 407.4));
            assert_eq!(place.top + place.height, edge(868.));
        }
    }

    #[test]
    fn only_overlapping_popups_are_cut_out() {
        let place = |left, top, width, height| Place {
            left,
            top,
            width,
            height,
        };
        let pane = place(100, 100, 50, 50);
        assert!(pane.meets(place(149, 149, 10, 10)));
        assert!(pane.meets(place(90, 90, 100, 100)));
        assert!(!pane.meets(place(150, 100, 10, 10)));
        assert!(!pane.meets(place(100, 60, 50, 40)));
    }

    #[test]
    fn colours_are_turned_round_for_gdi() {
        assert_eq!(gdi(0x123456).0, 0x563412);
    }
}
