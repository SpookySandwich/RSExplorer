//! Rounded selection cards used in a wrapping grid or a list. The outline
//! is outside the card so focus never displaces the icon or the label.
use crate::{fluent::Theme, focus};
use gpui::{
    Bounds, Div, IntoElement, ParentElement, Pixels, ScrollHandle, Stateful, Styled, Window,
    canvas, div, prelude::FluentBuilder, px, rgb,
};

const RADIUS: f32 = 5.;
pub(crate) const CLEARANCE: f32 = 20.;

// A page opens a little further down if its first group does not fit. Measure
// the real viewport before the scroll container prepaints so the first frame
// is already aligned.
pub(crate) fn open_group(scroll: ScrollHandle, height: Pixels) -> impl IntoElement {
    canvas(
        move |bounds, _, _| {
            let offset = scroll.offset();
            if offset.y == px(0.) && bounds.size.height > px(0.) {
                let reveal = opening_shift(height, bounds.size.height);
                if reveal > px(0.) {
                    scroll.set_offset(gpui::point(offset.x, -reveal));
                }
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

fn opening_shift(height: Pixels, viewport: Pixels) -> Pixels {
    // By what is missing, but no more than the space above the heading.
    (height - viewport).clamp(px(0.), px(4.))
}

/// Keep the whole outer keyboard outline in view. When entering the
/// first grid row, show as much of the group as possible before exposing
/// the next section, without moving the first card above the clearance.
pub(crate) fn reveal(scroll: &ScrollHandle, row: Bounds<Pixels>, section_end: Option<Pixels>) {
    let margin = px(CLEARANCE + focus::BAND);
    if let Some(end) = section_end {
        let view = scroll.bounds();
        let offset = scroll.offset();
        let limit = (row.top() - view.top() - margin).max(px(0.));
        let target = (end - view.bottom()).clamp(px(0.), limit);
        if offset.y > -target {
            scroll.set_offset(gpui::point(offset.x, (-target).max(-scroll.max_offset().y)));
            return;
        }
    }
    crate::scroll_focus::reveal(scroll, row, margin);
}

pub(crate) const INSET: f32 = 14.;
pub(crate) const GAP: f32 = 20.;
pub(crate) const STATUS: f32 = 46.;
const WIDTH: f32 = 264.;
const MIN_WIDTH: f32 = 168.;
const GRID_MARGIN: f32 = 11.;

pub(crate) fn grid(width: f32) -> (f32, usize) {
    let available = width - GRID_MARGIN;
    let pitch = WIDTH + GAP;
    let columns = (available / pitch).floor().max(1.) as usize;
    (available.clamp(MIN_WIDTH + GAP, pitch), columns)
}

pub(crate) fn style(row: Stateful<Div>, selected: bool, window: &Window) -> Stateful<Div> {
    let theme = Theme::for_window(window);
    let fill = theme.card_fill();
    row.rounded(px(RADIUS)).when(selected, |row| {
        let mark = div()
            .absolute()
            .inset_0()
            .rounded(px(RADIUS))
            .border(px(2.))
            .border_color(rgb(theme.field_accent()));
        row.bg(rgb(fill)).child(mark)
    })
}

pub(crate) fn frame(row: gpui::AnyElement, current: bool, window: &Window) -> gpui::AnyElement {
    if current && window.is_window_active() && window.last_input_was_keyboard() {
        let theme = Theme::for_window(window);
        focus::rounded(row, RADIUS, theme, theme.surface)
    } else {
        row
    }
}

/// A list of cards shares one set of column widths between the header
/// and its rows. The title gets extra room for the icon and the status slot.
#[derive(Clone, Copy)]
pub(crate) struct Columns {
    pub count: usize,
    pub width: f32,
    single: bool,
}

impl Columns {
    /// Cards of a `single` line have room for one more column.
    pub fn measure(width: f32, scale: f32, single: bool) -> Self {
        let count = [410., 520., 630., 740.]
            .into_iter()
            .take(if single { 4 } else { 3 })
            .take_while(|&at| width >= at)
            .count();
        let available = (width - 140.).max(0.);
        let share = available / (1.5 + count as f32);
        let width = if count == 0 {
            0.
        } else {
            (share * scale).round() / scale
        };
        Self {
            count,
            width,
            single,
        }
    }

    /// The outer card already contributes the trailing margin. Apply a
    /// single leading inset to each value relative to its column heading.
    pub fn value(self, text: gpui::SharedString, theme: Theme) -> Div {
        div()
            .flex_none()
            .w(px(self.width))
            .pl(px(if self.single { 2. } else { 5. }))
            .pr(px(if self.single { 22. } else { 23. }))
            .pt(px(1.))
            .line_height(px(16.))
            .truncate()
            .text_color(rgb(theme.card_caption()))
            .child(text)
    }
}

pub(crate) fn caption(
    title: gpui::SharedString,
    detail: Option<gpui::SharedString>,
    narrow: bool,
    theme: Theme,
) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .pl(px(12.))
        .pr(px(match detail {
            _ if narrow => 2.,
            Some(_) => 20.,
            None => 23.,
        }))
        .pt(px(1.))
        .child(div().truncate().line_height(px(16.)).child(title))
        .children(detail.map(|detail| {
            div()
                .truncate()
                .line_height(px(16.))
                .text_color(rgb(theme.card_caption()))
                .child(detail)
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_offset_is_bounded_by_heading_space() {
        // Live Explorer at 200%, seven 60-point rows and a heading.
        for (height, expected) in [
            (700., 0.),
            (469., 0.),
            (468.5, 0.5),
            (467., 2.),
            (465., 4.),
            (464.5, 4.),
            (350., 4.),
        ] {
            assert_eq!(opening_shift(px(469.), px(height)), px(expected));
        }
    }

    #[test]
    fn metadata_fields_share_the_same_thresholds_and_snap_to_whole_pixels() {
        for (width, count) in [
            (409., 0),
            (410., 1),
            (519., 1),
            (520., 2),
            (629., 2),
            (630., 3),
            (805., 3),
            (1590., 3),
        ] {
            for scale in [1., 1.25, 1.5, 1.75, 2.] {
                let fields = Columns::measure(width, scale, false);
                assert_eq!(fields.count, count);
                assert!((fields.width * scale - (fields.width * scale).round()).abs() < 0.001);
                assert!(fields.width * count as f32 <= width - 200.);
            }
        }
    }

    #[test]
    fn grid_wraps_at_a_complete_pitch_and_compresses_single_columns() {
        assert_eq!(grid(578.), (284., 1));
        assert_eq!(grid(579.), (284., 2));
        assert_eq!(grid(863.), (284., 3));
        assert_eq!(grid(223.), (212., 1));
        assert_eq!(grid(205.), (194., 1));
        assert!(grid(132.).0 > STATUS + 48. + GAP);
    }
}
