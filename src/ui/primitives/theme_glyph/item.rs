//! Windows' ItemsView uses the same corners and a one-device-pixel border
//! on a small Details row and on a large thumbnail. All rows of a given
//! height share one narrow strip per state. Only the middle stretches
//! when the list resizes, so the texture count is independent of width.

use super::Theme;
use gpui::{App, Bounds, Pixels, Window, point, px, size};
use windows::{
    Win32::{Foundation::SIZE, UI::Controls::*},
    core::{PCWSTR, w},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Current,
    Selected,
    Inactive,
    /// The heading of a group under the pointer.
    Heading,
    /// The heading of a closed group that is chosen.
    Closed {
        active: bool,
        hot: bool,
    },
    /// Where the keyboard is. Under the pointer the ring brings a fill of its own.
    Focus {
        hot: bool,
    },
}

/// The ring in the class of the items view, which has no name for its parts.
const FOCUS_RECT: i32 = 3;

const SIDE: i32 = 16;

impl Part {
    pub(super) fn resource(self, dark: bool) -> (PCWSTR, i32, i32) {
        let class = match (self, dark) {
            (Self::Focus { .. }, true) => w!("DarkMode_Explorer::ItemsView"),
            (Self::Focus { .. }, false) => w!("ItemsView"),
            (_, true) => w!("DarkMode_ItemsView::ListView"),
            (_, false) => w!("ItemsView::ListView"),
        };
        let (part, state) = match self {
            Self::Current => (LVP_LISTITEM.0, LISS_HOTSELECTED.0),
            Self::Selected => (LVP_LISTITEM.0, LISS_SELECTED.0),
            Self::Inactive => (LVP_LISTITEM.0, LISS_SELECTEDNOTFOCUS.0),
            Self::Heading => (LVP_GROUPHEADER.0, LVGH_OPENHOT.0),
            Self::Closed { hot: true, .. } => (LVP_GROUPHEADER.0, LVGH_CLOSESELECTEDHOT.0),
            Self::Closed { active: true, .. } => (LVP_GROUPHEADER.0, LVGH_CLOSESELECTED.0),
            Self::Closed { .. } => (LVP_GROUPHEADER.0, LVGH_CLOSESELECTEDNOTFOCUSED.0),
            Self::Focus { hot } => (FOCUS_RECT, 1 + i32::from(hot)),
        };
        (class, part, state)
    }

    pub(super) fn size(height: u16) -> SIZE {
        SIZE {
            cx: SIDE,
            cy: i32::from(height),
        }
    }

    pub(crate) fn paint(self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) -> bool {
        let theme = Theme::for_window(window);
        let scale = window.scale_factor();
        let side = px(SIDE as f32 / scale);
        if bounds.size.width < side || bounds.size.height < side {
            return false;
        }
        let height = (f32::from(bounds.size.height) * scale).round() as u16;
        let Some(image) = super::Part::Item(self, height).image(scale, theme, cx) else {
            return false;
        };
        for (x, w, src_x, src_w) in slices(bounds.origin.x, bounds.size.width, side) {
            let slice = |left, width| {
                Bounds::new(
                    point(left, bounds.origin.y),
                    size(width, bounds.size.height),
                )
            };
            if window
                .paint_image(
                    slice(x, w),
                    slice(src_x, src_w),
                    Default::default(),
                    image.clone(),
                    0,
                    false,
                )
                .is_err()
            {
                return false;
            }
        }
        true
    }
}

/// Clip the outer quarters at 1:1 and map the middle half onto the rest.
/// Each pair describes the visible destination and the full image that
/// places that part of the source under it.
fn slices(start: Pixels, len: Pixels, side: Pixels) -> [(Pixels, Pixels, Pixels, Pixels); 3] {
    let end = start + len;
    let cap = side * 0.25;
    let span = len - cap * 2.;
    [
        (start, cap, start, side),
        (start + cap, span, start + cap - span * 0.5, span * 2.),
        (end - cap, cap, end - side, side),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn corners_stay_at_device_resolution_and_slices_meet() {
        for scale in [1., 1.25, 1.5, 1.75, 2., 3.] {
            let start = px(401.);
            let len = px(1043.);
            let side = px(SIDE as f32 / scale);
            let mut edge = start;
            for ((at, width, origin, full), (first, last)) in slices(start, len, side)
                .into_iter()
                .zip([(0., 4.), (4., 12.), (12., 16.)])
            {
                assert!((at - edge).abs() < px(0.001));
                let source = |x: Pixels| ((x - origin) / full * SIDE as f32).round();
                assert_eq!(source(at), first);
                assert_eq!(source(at + width), last);
                if first != 4. {
                    assert_eq!((f32::from(width) * scale).round(), 4.);
                }
                edge = at + width;
            }
            assert!((edge - start - len).abs() < px(0.001));
        }
    }
}
