//! What the pointer carries: a picture in a window of its own, which goes where the pointer goes,
//! over any other window and past the edge of the one it came from. It takes no input. The window
//! it came from has the pointer until it is let go, and drops this to put the picture away.
use futures_channel::oneshot;
use gpui::{
    AnyElement, App, AppContext, Context, IntoElement, ParentElement, Pixels, Point, Render, Size,
    Styled, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div,
};
use windows::Win32::{
    Foundation::{HWND, POINT},
    Graphics::Gdi::ClientToScreen,
    UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWL_STYLE, GetWindowLongW, HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE,
        SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowLongW, SetWindowPos, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
    },
};

type Draw = dyn Fn(&mut Window, &mut App) -> AnyElement;

struct Picture(Box<Draw>);

impl Render for Picture {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child((self.0)(window, cx))
    }
}

pub(crate) struct Carried {
    hwnd: isize,
    /// Where in the picture the pointer holds it.
    grip: Point<Pixels>,
    _put_away: oneshot::Sender<()>,
}

/// A point of a window on the screen, in physical pixels.
pub(crate) fn on_screen(window: &Window, at: Point<Pixels>) -> Option<POINT> {
    let scale = window.scale_factor();
    let mut point = POINT {
        x: (f32::from(at.x) * scale).round() as i32,
        y: (f32::from(at.y) * scale).round() as i32,
    };
    let owner = HWND(crate::owner_hwnd(window)? as _);
    unsafe { ClientToScreen(owner, &mut point) }
        .as_bool()
        .then_some(point)
}

impl Carried {
    pub(crate) fn lift(
        window: &Window,
        pointer: Point<Pixels>,
        grip: Point<Pixels>,
        size: Size<Pixels>,
        draw: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
        cx: &mut App,
    ) -> Option<Self> {
        let place = on_screen(window, pointer - grip)?;
        let scale = window.scale_factor();
        let device = |length: Pixels| (f32::from(length) * scale).round() as i32;
        let (wide, high) = (device(size.width), device(size.height));
        let mut hwnd = None;
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(gpui::Bounds::new(
                window.bounds().origin,
                size,
            ))),
            kind: WindowKind::PopUp,
            focus: false,
            show: false,
            display_id: window.display(cx).map(|display| display.id()),
            window_min_size: Some(gpui::size(gpui::px(1.), gpui::px(1.))),
            is_resizable: false,
            is_movable: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let handle = cx
            .open_window(options, |window, cx| {
                hwnd = crate::owner_hwnd(window);
                if let Some(raw) = hwnd {
                    let handle = HWND(raw as _);
                    unsafe {
                        let styles = GetWindowLongW(handle, GWL_EXSTYLE) as u32;
                        let own = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT;
                        SetWindowLongW(handle, GWL_STYLE, WS_POPUP.0 as i32);
                        SetWindowLongW(handle, GWL_EXSTYLE, (styles | own.0) as i32);
                        let _ = SetWindowPos(
                            handle,
                            Some(HWND_TOPMOST),
                            place.x,
                            place.y,
                            wide,
                            high,
                            SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
                        );
                    }
                    window.bounds_changed(cx);
                }
                cx.new(|_| Picture(Box::new(draw)))
            })
            .ok()?;
        let (put_away, gone) = oneshot::channel();
        cx.spawn(async move |cx| {
            let _ = gone.await;
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        })
        .detach();
        Some(Self {
            hwnd: hwnd?,
            grip,
            _put_away: put_away,
        })
    }

    /// Takes the picture to where the pointer is in the window it came from.
    pub(crate) fn follow(&self, window: &Window, pointer: Point<Pixels>) {
        let Some(place) = on_screen(window, pointer - self.grip) else {
            return;
        };
        unsafe {
            let _ = SetWindowPos(
                HWND(self.hwnd as _),
                None,
                place.x,
                place.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}
