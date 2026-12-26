//! Win32 asks where the pointer is *before* delivering the corresponding
//! mouse move. The hit test point can also be different from GetCursorPos,
//! for example when the compositor checks a window as it is resized.
//! Expose the query through PlatformWindow::mouse_position for just this
//! synchronous callback. No synthetic movement, hover change, or capture.

use std::cell::Cell;

use gpui::{Pixels, Point};
use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT},
    Graphics::Gdi::ScreenToClient,
};

use crate::{
    util::{HiLoWord, logical_point},
    window::WindowsWindowState,
};

#[derive(Default)]
pub(crate) struct Query(Cell<Option<Point<Pixels>>>);

impl Query {
    fn at<R>(&self, client: POINT, scale: f32, test: impl FnOnce() -> R) -> R {
        let point = logical_point(client.x as f32, client.y as f32, scale);
        let previous = self.0.replace(Some(point));
        let answer = test();
        self.0.set(previous);
        answer
    }
}

/// Decode both coordinates as signed. Monitors to the left or above the
/// primary display have negative screen coordinates.
pub(crate) fn client_point(hwnd: HWND, lparam: LPARAM) -> Option<POINT> {
    let mut point = POINT {
        x: lparam.signed_loword().into(),
        y: lparam.signed_hiword().into(),
    };
    unsafe { ScreenToClient(hwnd, &mut point) }
        .as_bool()
        .then_some(point)
}

pub(crate) fn query<R>(state: &WindowsWindowState, client: POINT, test: impl FnOnce() -> R) -> R {
    state
        .fast_caption
        .at(client, state.scale_factor.get(), test)
}

pub(crate) fn position(state: &WindowsWindowState) -> Option<Point<Pixels>> {
    state.fast_caption.0.get()
}

#[cfg(test)]
mod tests {
    use gpui::{point, px};
    use windows::Win32::Foundation::POINT;

    use super::Query;

    #[test]
    fn scaled_position_is_local_to_each_caption_query() {
        let query = Query::default();
        let another = Query::default();
        query.at(POINT { x: 723, y: 27 }, 1.5, || {
            assert_eq!(query.0.get(), Some(point(px(482.), px(18.))));
            assert_eq!(another.0.get(), None);
            query.at(POINT { x: -12, y: 4 }, 2., || {
                assert_eq!(query.0.get(), Some(point(px(-6.), px(2.))));
            });
            assert_eq!(query.0.get(), Some(point(px(482.), px(18.))));
        });
        assert_eq!(query.0.get(), None);
    }
}
