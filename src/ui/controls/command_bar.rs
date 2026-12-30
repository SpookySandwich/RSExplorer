//! The geometry of a XAML command bar: how wide each command is, and which of them fit.
//!
//! Every command owns a slot. Slots follow one another without a gap, so a command's place is
//! the sum of the slots before it, and a bar drops whole slots from its right end when it runs
//! out of room. A rule is a slot like any other and goes the same way.

use crate::text_mode::{laid_out, laid_sum};
use gpui::Window;

/// The bar's own inset, of which it has two. Then the slot of a command that shows only its
/// glyph, a rule and what is free on each side of it, and the button that opens the rest.
pub(crate) const START: f32 = 2.;
pub(crate) const GLYPH: f32 = 48.;
pub(crate) const RULE: f32 = 1.;
pub(crate) const RULE_MARGIN: f32 = 2.;
pub(crate) const MORE: f32 = 48.;
/// How high a slot is, where in it a command begins, and where a rule does and how high that is.
pub(crate) const SLOT_HEIGHT: f32 = 47.;
pub(crate) const TOP: f32 = 3.;
pub(crate) const RULE_TOP: f32 = 8.;
pub(crate) const RULE_HEIGHT: f32 = 32.;
/// The room a bar keeps between that button and the commands at its other end.
const MORE_END: f32 = 8.;

/// Outside a command's surface. A command of the page itself stands closer to its neighbours
/// than one an extension supplies. It is two points, but the smaller number of pixels where they
/// end in half of one, as at 125 and 175%.
pub(crate) const NEAR: f32 = 1.9;
pub(crate) const FAR: f32 = 4.;

/// Inside a named command: the inset before its glyph and after its last part, the glyph, and
/// the gap before its word.
pub(crate) const INSET: f32 = 12.;
pub(crate) const ICON: f32 = 16.;
pub(crate) const GAP: f32 = 8.;
/// Between the word and the arrow of a command that opens a menu, and the arrow.
pub(crate) const ARROW_GAP: f32 = 5.;
pub(crate) const ARROW: f32 = 8.;

/// A word's width as XAML lays it out: whole device pixels, never fewer than the word needs.
pub(crate) fn label_width(label: &str, window: &Window) -> f32 {
    crate::text_mode::control_width(label, crate::text_mode::CAPTION_SIZE, window)
}

/// The surface of a command with a word, by the width of the word.
pub(crate) fn named(label: f32) -> f32 {
    INSET + ICON + GAP + label + INSET
}

/// The surface of a command with a word and an arrow.
pub(crate) fn menu(label: f32) -> f32 {
    named(label) + ARROW_GAP + ARROW
}

/// The slot of something this wide with a margin on both sides, in whole device pixels.
pub(crate) fn slot(width: f32, margin: f32, scale: f32) -> f32 {
    laid_out(width, scale) + 2. * laid_out(margin, scale)
}

/// The slot of a rule. `after` is what is free behind it: less before commands that are only
/// their glyphs than before one with a margin of its own.
pub(crate) fn rule(after: f32, scale: f32) -> f32 {
    laid_sum(&[RULE_MARGIN, RULE, after], scale)
}

/// Takes slots from left to right until one does not fit.
pub(crate) struct Room {
    left: f32,
    full: bool,
}

impl Room {
    /// `width` is the whole bar and `trailing` what stands at its other end.
    pub(crate) fn new(width: f32, trailing: f32, scale: f32) -> Self {
        Self {
            left: width - laid_sum(&[START, START, MORE, MORE_END], scale) - trailing,
            full: false,
        }
    }

    pub(crate) fn take(&mut self, slot: f32) -> bool {
        self.full |= self.left < slot;
        if !self.full {
            self.left -= slot;
        }
        !self.full
    }
}

/// A bar gives up a command as soon as it does not fit, and takes it back only once there is a
/// pixel to spare, so a window dragged to and fro over the edge does not flicker. `fit` lays the
/// commands out for a width and says how many slots it kept.
pub(crate) fn settle<P: Copy>(
    width: f32,
    scale: f32,
    before: Option<P>,
    taken: impl Fn(&P) -> usize,
    fit: impl Fn(f32) -> P,
) -> P {
    let next = fit(width);
    match before {
        Some(old) if taken(&next) > taken(&old) => {
            let sparing = fit(width - 1. / scale);
            if taken(&sparing) > taken(&old) {
                sparing
            } else {
                old
            }
        }
        _ => next,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_as_wide_as_file_explorer_has_it() {
        assert_eq!((named(37.), menu(25.), menu(26.)), (85., 86., 87.));
    }

    #[test]
    fn a_slot_is_as_wide_as_its_rounded_parts() {
        let pixels = |width, margin, scale| slot(width, margin, scale) * scale;
        assert_eq!(pixels(GLYPH, 0., 1.5), 72.);
        for (scale, near, rules) in [
            (1., 2., (5., 5.)),
            (1.25, 2., (6., 7.)),
            (1.5, 3., (8., 8.)),
            (1.75, 3., (9., 10.)),
            (2., 4., (10., 10.)),
        ] {
            assert_eq!(pixels(0., NEAR, scale), 2. * near, "at {scale}");
            let pixels = |after| (rule(after, scale) * scale).round();
            assert_eq!((pixels(NEAR), pixels(RULE_MARGIN)), rules, "at {scale}");
        }
    }

    #[test]
    fn nothing_after_a_command_without_room_comes_back() {
        let mut room = Room::new(4. + 48. + 8. + 100., 0., 1.);
        assert!(room.take(60.));
        assert!(!room.take(48.));
        assert!(!room.take(5.));
    }

    #[test]
    fn a_command_returns_a_pixel_later_than_it_left() {
        let fit = |width: f32| usize::from(width >= 700.);
        let settle = |width, before| settle(width, 1., Some(before), |n| *n, fit);
        assert_eq!(settle(700., 1), 1);
        assert_eq!(settle(699., 1), 0);
        assert_eq!(settle(700., 0), 0);
        assert_eq!(settle(701., 0), 1);
    }
}
