//! The same small set of native scroll parts serves every viewport length.
use super::{Interaction, Theme};
use gpui::{Along, App, Axis, Bounds, Pixels, Window, px};
use windows::{
    Win32::{Foundation::SIZE, UI::Controls::*},
    core::{PCWSTR, w},
};

pub(crate) const BAND: f32 = 17.;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Arrow {
        axis: Axis,
        forward: bool,
        state: Interaction,
    },
    Thumb {
        axis: Axis,
        expanded: bool,
    },
}

impl Part {
    pub(super) fn resource(self, dark: bool) -> (PCWSTR, i32, i32) {
        use Interaction::*;
        let class = if dark {
            w!("DarkMode_Explorer::ScrollBar")
        } else {
            w!("Explorer::ScrollBar")
        };
        let (part, state) = match self {
            Self::Arrow {
                axis,
                forward,
                state,
            } => {
                // "Hover" belongs to the whole scroll bar. "Hot" belongs
                // to the particular arrow under the pointer.
                let states = match (axis, forward) {
                    (Axis::Vertical, false) => [ABS_UPHOVER, ABS_UPHOT, ABS_UPPRESSED],
                    (Axis::Vertical, true) => [ABS_DOWNHOVER, ABS_DOWNHOT, ABS_DOWNPRESSED],
                    (Axis::Horizontal, false) => [ABS_LEFTHOVER, ABS_LEFTHOT, ABS_LEFTPRESSED],
                    (Axis::Horizontal, true) => [ABS_RIGHTHOVER, ABS_RIGHTHOT, ABS_RIGHTPRESSED],
                };
                let index = match state {
                    Rest => 0,
                    Hot => 1,
                    Pressed => 2,
                };
                (SBP_ARROWBTN, states[index].0)
            }
            Self::Thumb { axis, expanded } => (
                if axis == Axis::Horizontal {
                    SBP_THUMBBTNHORZ
                } else {
                    SBP_THUMBBTNVERT
                },
                if expanded { SCRBS_HOVER } else { SCRBS_NORMAL }.0,
            ),
        };
        (class, part.0, state)
    }

    pub(super) fn size(self, dpi: u32) -> SIZE {
        let band = (BAND * dpi as f32 / 96.).round() as i32;
        match self {
            Self::Arrow { .. } => SIZE { cx: band, cy: band },
            Self::Thumb {
                axis: Axis::Horizontal,
                ..
            } => SIZE {
                cx: 2 * band,
                cy: band,
            },
            Self::Thumb {
                axis: Axis::Vertical,
                ..
            } => SIZE {
                cx: band,
                cy: 2 * band,
            },
        }
    }

    pub(crate) fn paint(self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) -> bool {
        let theme = Theme::for_window(window);
        let Some(image) = super::Part::Scroll(self).image(window.scale_factor(), theme, cx) else {
            return false;
        };
        let mut draw = |clip, scaled| {
            window
                .paint_image(clip, scaled, Default::default(), image.clone(), 0, false)
                .is_ok()
        };
        let Self::Thumb { axis, .. } = self else {
            return draw(bounds, bounds);
        };
        let length = f32::from(bounds.size.along(axis));
        let band = BAND;
        if length < band * 1.5 {
            return draw(bounds, bounds);
        }
        let slice = |start: f32, len: f32| {
            Bounds::new(
                bounds.origin.apply_along(axis, |p| p + px(start)),
                bounds.size.apply_along(axis, |_| px(len)),
            )
        };
        // Keep both ends at 1:1 device resolution. Only the straight center
        // of the themed sample can stretch when the list length changes.
        let cap = band * 0.5;
        let center = length - 2. * cap;
        draw(slice(0., cap), slice(0., 2. * band))
            && draw(slice(cap, center), slice(cap - center * 0.5, 2. * center))
            && draw(
                slice(length - cap, cap),
                slice(length - 2. * band, 2. * band),
            )
    }
}
