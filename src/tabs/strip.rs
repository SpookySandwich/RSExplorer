//! Tab-strip geometry. Pointer positions, scrolling, and the insertion gap share
//! the same logical coordinates at every scale. A drag changes nothing until
//! release, so Escape or a lost capture cannot reorder the saved session.

use gpui::{
    IntoElement, PathBuilder, Pixels, Point, Rgba, SpringConfig, Styled, canvas, point, px,
};

use crate::text_mode::{laid_out, laid_sum};

pub(super) const HEIGHT: f32 = 40.;
/// What is free before the tabs and above them. It is two margins, which XAML rounds one by one.
const INSETS: [f32; 2] = [2., 6.];
const TAB_INSET: f32 = INSETS[0] + INSETS[1];
pub(super) const TAB_HEIGHT: f32 = HEIGHT - TAB_INSET;

pub(super) fn inset(scale: f32) -> f32 {
    laid_sum(&INSETS, scale)
}

/// The height of the strip where nothing of it is off the screen.
pub(crate) fn whole_height(scale: f32) -> f32 {
    laid_out(TAB_HEIGHT, scale) + inset(scale)
}

/// The gap above the tabs. A maximized Explorer keeps its layout but Windows
/// pushes the top frame off the screen, hiding that much of the gap: all of
/// it at 100%, all but three pixels at 200%. GPUI already starts a maximized
/// window's content at the screen edge, so subtract the hidden part here.
/// Full screen keeps the gap: its sliding top bar is measured with it.
pub(super) fn tab_top(window: &gpui::Window) -> f32 {
    let scale = window.scale_factor();
    let gap = inset(scale);
    if !window.is_maximized() || window.is_fullscreen() {
        return gap;
    }
    (gap - crate::windows_ui::maximized_overhang(window)).max(0.)
}

/// The strip's height in this window state.
pub(crate) fn height(window: &gpui::Window) -> f32 {
    TAB_HEIGHT + tab_top(window)
}
pub(super) const CAPTION_BUTTON: f32 = 46.;
pub(super) const CAPTION_BUTTONS: f32 = CAPTION_BUTTON * 3.;
pub(super) const CAPTION_HEIGHT: f32 = 32.;
pub(super) const NEW_TAB_WIDTH: f32 = 32.;
pub(super) const NEW_TAB_GAP: f32 = 7.;
/// Above the button, from the top of the tabs: five points, or the pixel below where they end
/// in half of one.
pub(super) const NEW_TAB_TOP: f32 = 4.9;
pub(super) const DISMISS_SIZE: f32 = 12.;
pub(super) const SCROLLER: f32 = 37.;
pub(super) const TRAILING_GAP: f32 = 2.;
const EDGE: f32 = 4.;
const FOCUS_MARGIN: f32 = 20.;
pub(super) const CLOSE_WIDTH: f32 = 32.;
pub(super) const CLOSE_HEIGHT: f32 = 24.;
pub(super) const CLOSE_MARGIN: f32 = 4.;
/// What is left before the icon of a carried tab and behind its close button, inside its edge.
pub(super) const CARD_START: f32 = 6.;
pub(super) const CARD_END: f32 = 2.;
/// How much of the other tabs shows while one is carried.
pub(super) const ASIDE: f32 = 0.5;
const TAB_WIDTH: f32 = 240.;
// Keep the tab icon, a label, and the close target together at every width.
// Explorer also leaves a draggable 40-point gap before the caption controls.
const MIN_WIDTH: f32 = 100.;
const DRAG_GAP: f32 = 40.;
/// Explorer gives its tabs no less than this, and lets the window's buttons cover what is after.
const LEAST: f32 = 31.;
const FIXED_WIDTH: f32 = TAB_INSET * 2. + NEW_TAB_GAP + NEW_TAB_WIDTH + DRAG_GAP + CAPTION_BUTTONS;
const DRAG_SLOP: f64 = 4.;
const SCROLL_ZONE: f32 = 22.;
const SCROLL_SPEED: f32 = 540.;
// Critically damped so a tab settles without crossing back over the pointer.
pub(super) const SLIDE: SpringConfig = SpringConfig::new(52. * 52., 104., 1.);

#[derive(Clone, Copy, Debug)]
pub(super) struct Strip {
    pub(super) count: usize,
    pub(super) width: f32,
    pub(super) overflow: bool,
    pub(super) left: f32,
    pub(super) viewport: f32,
    /// What there is for the arrows and the tabs, when even the arrows need more.
    pub(super) clip: Option<f32>,
}

impl Strip {
    pub(super) fn new(window: f32, count: usize, scale: f32) -> Self {
        let available = (window - FIXED_WIDTH).max(LEAST);
        // XAML rounds one item to device pixels and repeats it, including
        // the final item. Rounding each boundary instead drifts by a pixel
        // on alternating items and pushes the Add button off its centre.
        let ideal = (available / count.max(1) as f32).clamp(MIN_WIDTH, TAB_WIDTH);
        let width = (ideal * scale).round() / scale;
        let overflow = MIN_WIDTH * count as f32 > available;
        let inset = inset(scale);
        let (left, viewport) = if overflow {
            (
                inset + SCROLLER,
                (available - 2. * (SCROLLER + TRAILING_GAP)).max(0.),
            )
        } else {
            (inset, width * count as f32)
        };
        let clip = available - TRAILING_GAP;
        let arrows = SCROLLER * 2. + TRAILING_GAP;
        Self {
            clip: (overflow && clip < arrows).then_some(clip),
            count,
            width,
            overflow,
            left,
            viewport,
        }
    }

    pub(super) fn max_scroll(self) -> f32 {
        if self.overflow {
            (self.count as f32 * self.width + 2. * EDGE - self.viewport).max(0.)
        } else {
            0.
        }
    }

    /// The first and last tabs have breathing room *inside* the clip.
    /// Scrolling across a tab can occupy that space too.
    fn start(self, index: usize) -> f32 {
        index as f32 * self.width + if self.overflow { EDGE } else { 0. }
    }

    pub(super) fn reveal(self, index: usize, scroll: f32) -> f32 {
        self.bring_into_view(self.start(index), self.width, 0., TRAILING_GAP, scroll)
    }

    pub(super) fn focus(self, index: usize, close: bool, selected: bool, scroll: f32) -> f32 {
        let (start, width) = if close {
            (
                self.start(index) + self.width - CLOSE_MARGIN - CLOSE_WIDTH - f32::from(!selected),
                CLOSE_WIDTH,
            )
        } else {
            (self.start(index), self.width)
        };
        self.bring_into_view(start, width, FOCUS_MARGIN, FOCUS_MARGIN, scroll)
    }

    fn bring_into_view(self, start: f32, width: f32, before: f32, after: f32, scroll: f32) -> f32 {
        let spare = (self.viewport - width).max(0.);
        let before = before.min(spare / 2.);
        let after = after.min(spare - before);
        scroll
            .min(start - before)
            .max(start + width + after - self.viewport)
            .clamp(0., self.max_scroll())
    }

    pub(super) fn tab_x(self, index: usize, scroll: f32) -> f32 {
        self.left + self.start(index) - scroll
    }

    /// Paint the viewport and its immediate neighbours. Keep the selected
    /// tab mounted too, so scrolling it out of view cannot remove the tab
    /// list's keyboard focus target or its accessibility selection.
    pub(super) fn slots(
        self,
        scroll: f32,
        active: usize,
        focus: Option<usize>,
    ) -> impl Iterator<Item = usize> + Clone {
        let first = ((scroll / self.width).floor() as usize).saturating_sub(1);
        let last = (((scroll + self.viewport) / self.width).ceil() as usize + 1).min(self.count);
        let focus = focus.filter(|&i| i < self.count).unwrap_or(active);
        let pinned = [
            Some(active.min(focus)),
            (focus != active).then(|| active.max(focus)),
        ];
        pinned
            .into_iter()
            .flatten()
            .filter(move |&i| i < first)
            .chain(first..last)
            .chain(pinned.into_iter().flatten().filter(move |&i| i >= last))
    }
}

pub(super) use crate::tab_view::moved;

/// A tab that is held, and carried once the pointer has gone a little way with it.
#[derive(Clone, Copy, Debug)]
pub(super) struct TabDrag {
    pub(super) source: usize,
    press: Point<Pixels>,
    /// Where in the tab the pointer holds it.
    pub(super) grip: Point<Pixels>,
    pointer: Point<Pixels>,
    lifted: bool,
    /// The place in the strip the tab would have, or none while it is outside the tabs.
    pub(super) over: Option<usize>,
    /// The place the other tabs have made room at.
    pub(super) settled: Option<usize>,
}

impl TabDrag {
    pub(super) fn new(
        source: usize,
        press: Point<Pixels>,
        layout: Strip,
        scroll: f32,
        top: f32,
    ) -> Self {
        Self {
            source,
            press,
            grip: press - point(px(layout.tab_x(source, scroll)), px(top)),
            pointer: press,
            lifted: false,
            over: Some(source),
            settled: Some(source),
        }
    }

    pub(super) fn track(&mut self, pointer: Point<Pixels>) -> bool {
        self.pointer = pointer;
        self.lifted |= (pointer - self.press).magnitude() >= DRAG_SLOP;
        self.lifted
    }

    pub(super) fn lifted(&self) -> bool {
        self.lifted
    }

    /// The place in its own strip that the pointer has the tab at.
    pub(super) fn slot(self, layout: Strip, scroll: f32, top: f32) -> Option<usize> {
        let before = self.over.unwrap_or(self.source);
        layout
            .insertion(self.pointer, scroll, top, before)
            .map(|slot| slot.min(layout.count - 1))
    }

    /// How many widths a tab is moved aside to make room.
    pub(super) fn shift(self, index: usize) -> f32 {
        let settled = self.settled.unwrap_or(self.source);
        if self.lifted && index != self.source {
            moved(index, self.source, settled) as f32 - index as f32
        } else {
            0.
        }
    }

    /// Speed in logical pixels per second. Holding over an edge continues
    /// scrolling even while the pointer is still.
    pub(super) fn scroll_speed(self, layout: Strip, scroll: f32) -> f32 {
        if !layout.overflow || !self.lifted || self.over.is_none() {
            return 0.;
        }
        let x = f32::from(self.pointer.x) - layout.left;
        if x < SCROLL_ZONE && scroll > 0. {
            -SCROLL_SPEED * (1. - x / SCROLL_ZONE).clamp(0., 1.)
        } else if x > layout.viewport - SCROLL_ZONE && scroll < layout.max_scroll() {
            SCROLL_SPEED * (1. - (layout.viewport - x) / SCROLL_ZONE).clamp(0., 1.)
        } else {
            0.
        }
    }
}

impl Strip {
    /// The place among the tabs for one at the pointer, which was at another before, or none
    /// when the pointer is not on the tabs. A tab only gives way once the pointer is past its
    /// middle, coming from either side.
    pub(super) fn insertion(
        self,
        pointer: Point<Pixels>,
        scroll: f32,
        top: f32,
        before: usize,
    ) -> Option<usize> {
        let (x, y) = (f32::from(pointer.x), f32::from(pointer.y));
        let tabs = self.left..self.left + self.viewport;
        if self.count == 0 || !tabs.contains(&x) || !(top..top + TAB_HEIGHT).contains(&y) {
            return None;
        }
        let at = ((x - self.tab_x(0, scroll)) / self.width).max(0.);
        let nearest = (at as usize).min(self.count - 1);
        Some(if at - nearest as f32 >= 0.5 {
            nearest + usize::from(before > nearest)
        } else {
            nearest.saturating_sub(usize::from(before < nearest))
        })
    }
}

/// Concave fillets at the foot of the selected tab. Paint them outside the
/// clipped viewport so the first and last tab can curve into the address row.
pub(super) fn shoulders(x: f32, width: f32, fill: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            for (edge, sign) in [(x, -1.), (x + width, 1.)] {
                let corner = bounds.bottom_left() + point(px(edge), px(0.));
                let mut path = PathBuilder::fill();
                path.move_to(corner - point(px(0.), px(4.)));
                path.curve_to(corner + point(px(4. * sign), px(0.)), corner);
                path.line_to(corner);
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, fill);
                }
            }
        },
    )
    .absolute()
    .left_0()
    .top_0()
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizing_and_selected_tab_visibility_follow_the_window() {
        let wide = Strip::new(1387., 2, 1.);
        assert_eq!(wide.width, 240.);
        assert_eq!(
            wide.left + wide.viewport + NEW_TAB_GAP + NEW_TAB_WIDTH / 2.,
            511.
        );
        assert!(!wide.overflow);
        let medium = Strip::new(891., 5, 1.);
        assert!(!medium.overflow);
        assert_eq!(medium.width, 132.);
        let narrow = Strip::new(600., 9, 1.);
        assert!(narrow.overflow);
        assert_eq!(narrow.width, MIN_WIDTH);
        assert_eq!(narrow.reveal(8, 0.), narrow.max_scroll() - 2.);
        assert_eq!(narrow.reveal(0, narrow.max_scroll()), 4.);
        assert_eq!(wide.reveal(1, narrow.max_scroll()), 0.);
    }

    #[test]
    fn the_strip_is_as_high_as_file_explorer_has_it() {
        for (scale, inset_, height) in [
            (1., 8., 40.),
            (1.25, 11., 51.),
            (1.5, 12., 60.),
            (1.75, 15., 71.),
            (2., 16., 80.),
        ] {
            let pixels = |points: f32| (points * scale).round();
            assert_eq!(pixels(inset(scale)), inset_, "at {scale}");
            assert_eq!(pixels(whole_height(scale)), height, "at {scale}");
        }
    }

    #[test]
    fn focus_and_selection_reveal_different_rectangles() {
        let strip = Strip::new(500., 3, 1.);
        assert_eq!((strip.left, strip.viewport), (45., 189.));
        assert_eq!(strip.tab_x(0, 0.), 49.);
        assert_eq!(strip.tab_x(0, strip.reveal(0, 80.)), 45.);
        assert_eq!(strip.tab_x(1, strip.reveal(1, 0.)), 132.);
        assert_eq!(strip.tab_x(1, strip.focus(1, false, false, 0.)), 114.);
        assert_eq!(strip.tab_x(1, strip.focus(1, false, false, 119.)), 65.);
        assert_eq!(strip.tab_x(2, strip.focus(2, false, false, 0.)), 130.);
        assert_eq!(strip.tab_x(0, strip.focus(0, true, true, 84.)), 1.);
    }

    #[test]
    fn the_last_close_button_fits_before_overflow() {
        for count in 1..=6 {
            let exact = 233. + 100. * count as f32;
            let fit = Strip::new(exact, count, 1.);
            assert_eq!((fit.overflow, fit.width), (false, 100.));
            let squeezed = Strip::new(exact - 1., count, 1.);
            assert!(squeezed.overflow);
            assert_eq!(squeezed.tab_x(0, 0.), 49.);
            assert_eq!(squeezed.width, 100.);
            assert_eq!(squeezed.left + squeezed.viewport, exact - 1. - 266.);
        }
        assert_eq!(Strip::new(415., 1, 1.).width, 182.);
        assert_eq!(Strip::new(648., 2, 1.).width, 208.);
        assert_eq!(Strip::new(648., 2, 2.).width, 207.5);
        assert_eq!(Strip::new(798., 3, 1.).width, 188.);
        assert_eq!(Strip::new(798., 3, 1.5).width, 282.5_f32.round() / 1.5);
    }

    #[test]
    fn a_window_too_small_for_the_arrows_cuts_them_off() {
        // Where the New tab button is in Explorer, by the width of the window and its frame.
        for (window, add) in [
            (400., 172.),
            (330., 102.),
            (300., 72.),
            (280., 52.),
            (200., 52.),
        ] {
            let strip = Strip::new(window - 16., 7, 1.);
            let end = strip.clip.map_or(
                strip.left + strip.viewport + SCROLLER + TRAILING_GAP,
                |clip| TAB_INSET + clip,
            );
            assert_eq!(8. + end + NEW_TAB_GAP, add, "in a window of {window}");
        }
    }

    #[test]
    fn scrolling_keeps_one_selected_tab_without_mounting_all_siblings() {
        let layout = Strip::new(537., 64, 1.);
        for active in [0, 31, 63] {
            for scroll in [0., layout.reveal(31, 0.), layout.max_scroll()] {
                let indices: Vec<_> = layout.slots(scroll, active, Some(42)).collect();
                assert!(indices.contains(&active) && indices.contains(&42));
                assert!(indices.windows(2).all(|pair| pair[0] < pair[1]));
                assert!(indices.len() <= 9);
            }
        }
        assert_eq!(
            Strip::new(1387., 2, 1.)
                .slots(0., 1, None)
                .collect::<Vec<_>>(),
            [0, 1]
        );
    }

    #[test]
    fn a_tab_gives_way_past_its_middle_from_either_side() {
        let layout = Strip::new(1400., 4, 1.);
        let mut drag = TabDrag::new(1, point(px(261.), px(17.)), layout, 0., 8.);
        assert_eq!(drag.grip, point(px(13.), px(9.)));
        assert!(!drag.track(point(px(263.), px(18.))));
        let mut at = |x: f32| {
            assert!(drag.track(point(px(x), px(19.))));
            drag.over = drag.slot(layout, 0., 8.);
            drag.settled = drag.over;
            (drag.over.unwrap(), [0, 2, 3].map(|index| drag.shift(index)))
        };
        // The tabs are 240 wide from 8 on.
        assert_eq!(at(280.), (1, [0., 0., 0.]));
        assert_eq!(at(607.), (1, [0., 0., 0.]));
        assert_eq!(at(609.), (2, [0., -1., 0.]));
        // Going back, the pointer has to pass the middle of its own old place.
        assert_eq!(at(490.), (2, [0., -1., 0.]));
        assert_eq!(at(369.), (2, [0., -1., 0.]));
        assert_eq!(at(367.), (1, [0., 0., 0.]));
        assert_eq!(at(127.), (0, [1., 0., 0.]));
        assert_eq!(at(960.), (3, [0., -1., -1.]));
    }

    #[test]
    fn a_tab_has_no_place_outside_the_tabs() {
        let layout = Strip::new(1400., 2, 1.);
        let mut drag = TabDrag::new(0, point(px(20.), px(16.)), layout, 0., 8.);
        for (x, y) in [(20., 7.), (20., 40.), (7., 16.), (489., 16.)] {
            drag.track(point(px(x), px(y)));
            assert_eq!(drag.slot(layout, 0., 8.), None, "{x},{y}");
        }
        // One of another window goes in front of a tab or behind it, by its middle.
        let place = |x: f32| layout.insertion(point(px(x), px(16.)), 0., 8., 2);
        assert_eq!([100., 200., 300., 400.].map(place), [0, 1, 1, 2].map(Some));
    }

    #[test]
    fn a_carried_tab_scrolls_the_strip_at_its_ends() {
        let layout = Strip::new(600., 24, 1.);
        let mut drag = TabDrag::new(2, point(px(153.), px(16.)), layout, 100., 8.);
        // The tabs show from 45 to 334 here.
        drag.track(point(px(325.), px(16.)));
        drag.over = drag.slot(layout, 100., 8.);
        assert!(drag.scroll_speed(layout, 100.) > 0.);
        assert_eq!(drag.scroll_speed(layout, layout.max_scroll()), 0.);
        drag.over = None;
        assert_eq!(drag.scroll_speed(layout, 100.), 0.);
    }
}
