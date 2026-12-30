//! A text field anchored to a label. The anchor participates in normal row
//! layout. A floating editor may extend over neighboring cells, never outside
//! the viewport, and never reflows the grid while typing.
use crate::{
    fluent::Theme,
    list_text::{self, Measurer},
};
use gpui::{
    AnyElement, AvailableSpace, Bounds, ContentMask, Div, InteractiveElement, IntoElement,
    ParentElement, Pixels, SharedString, Stateful, StatefulInteractiveElement, Styled, canvas, div,
    point, px, rgb, size,
};
use std::{cell::OnceCell, rc::Rc};

pub(crate) const FONT: f32 = 12.;
const BORDER: f32 = 1.;
const AIR: f32 = 4.;
const MIN_WIDTH: f32 = 42.;
/// The edit control's internal margin is larger on both sides of centered text.
const CENTER_MARGIN: f32 = 3.;
pub const LABEL_INSET: f32 = 2.;

/// A virtualized label can scroll out of existence while being edited. Its
/// first layout determines the position, but only the viewport owns the
/// actual field, its focus handle, IME state and event dispatch node.
#[derive(Clone)]
pub(crate) struct Anchor {
    initial: Rc<OnceCell<Bounds<Pixels>>>,
    line: Pixels,
}

impl Anchor {
    pub fn new(scale: f32) -> Self {
        Self {
            initial: Rc::default(),
            line: px(list_text::line_height(scale) + AIR),
        }
    }

    pub fn slot(&self) -> Div {
        let initial = self.initial.clone();
        div().w_full().min_w_0().h(self.line).max_h_full().child(
            canvas(
                move |bounds, _, _| {
                    if bounds.size.width > px(0.) && bounds.size.height > px(0.) {
                        let _ = initial.set(bounds);
                    }
                },
                |_, _, _, _| {},
            )
            .size_full(),
        )
    }

    /// Mount after the slots have been measured, outside the scroller.
    /// Keep clipping to the current viewport on split-pane and window resizes.
    pub fn host(&self, input: impl IntoElement) -> AnyElement {
        let initial = self.initial.clone();
        let mut field = input.into_any_element();
        canvas(
            move |viewport, window, cx| {
                let origin = initial.get()?;
                let available = size(
                    AvailableSpace::Definite(origin.size.width),
                    AvailableSpace::Definite(origin.size.height),
                );
                let mask = ContentMask { bounds: viewport };
                window.with_content_mask(Some(mask), |window| {
                    field.prepaint_as_root(origin.origin, available, window, cx);
                });
                Some(field)
            },
            |viewport, field, window, cx| {
                if let Some(mut field) = field {
                    window.with_content_mask(Some(ContentMask { bounds: viewport }), |window| {
                        field.paint(window, cx);
                    });
                }
            },
        )
        .absolute()
        .left_0()
        .top_0()
        .size_full()
        .into_any_element()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Style {
    /// Stay inside the label's existing column, e.g. a tree node.
    Embedded,
    /// Grow toward the trailing edge of the scrollable surface.
    Row { trailing: f32, table: bool },
    /// Grow from the center, wrapping at the edges of the item.
    Centered,
}

impl Style {
    pub fn wraps(self, value: &str) -> bool {
        // Keep an accidentally pasted document editable without generating
        // thousands of line layouts. The host handles validation on submit.
        self == Self::Centered && value.len() <= 4096
    }

    pub fn frame(
        self,
        input: Stateful<Div>,
        value: SharedString,
        theme: Theme,
        viewport: ContentMask<Pixels>,
        scale: f32,
    ) -> Div {
        let palette = theme.edit_palette();
        let line = list_text::line_height(scale);
        let height = px(line + AIR);
        let centered = self == Self::Centered;
        let pixel = scale.recip();
        let margin = if centered {
            CENTER_MARGIN
        } else {
            BORDER + pixel
        };
        // The label's ink and both sides of the Windows edit frame are
        // measured in device pixels. The extra typing room scales with DPI.
        let text = if value.is_ascii() {
            list_text::nominal_width(&value, scale)
        } else {
            list_text::measure(&value, scale)
        };
        let ideal = (text + if centered { 36. } else { 32. } + 2. * pixel).max(MIN_WIDTH);
        let field = input
            .flex_none()
            .px(px(margin - BORDER))
            .bg(rgb(palette.fill))
            .border_1()
            .border_color(rgb(palette.edge))
            .occlude()
            .on_click(|_, _, cx| cx.stop_propagation());
        let anchor = div()
            .key_context("RSExplorerEditor")
            .w_full()
            .min_w_0()
            .h(height)
            .max_h_full()
            .flex()
            .items_center();
        if self == Self::Embedded {
            return anchor.child(field.w(px(ideal)).max_w_full().h_full().min_w_0());
        }
        let floating = canvas(
            move |bounds, window, cx| {
                let pane = viewport.bounds;
                if pane.size.width <= px(0.) || pane.size.height <= px(0.) {
                    return;
                }
                let min = (pane.size.width).min(px(MIN_WIDTH));
                let trailing = if let Self::Row { trailing, .. } = self {
                    px(trailing)
                } else {
                    px(0.)
                };
                let right = (pane.right() - trailing).max(pane.left() + min);
                // Align the edit control's first character with the label
                // before subtracting the border and its internal margin.
                let left = (bounds.left() + px(LABEL_INSET - pixel - margin))
                    .clamp(pane.left(), right - min);
                let max = if centered {
                    (bounds.size.width + px(2. * BORDER))
                        .min(pane.size.width)
                        .max(min)
                } else {
                    right - left
                };
                let width = px(ideal).min(max);
                let count = if self.wraps(&value) {
                    wrapped_lines(&value, f32::from(width) - 2. * margin, scale).len()
                } else {
                    1
                };
                let height = px(count as f32 * line + AIR).min(pane.size.height);
                let x = if centered {
                    bounds.center().x - width / 2.
                } else {
                    left
                };
                let y = if centered {
                    bounds.top() - px(LABEL_INSET)
                } else {
                    let bias = if matches!(self, Self::Row { table: true, .. }) {
                        list_text::table_offset(scale)
                    } else {
                        0.
                    };
                    bounds.center().y - height / 2. + px(bias)
                };
                let origin = point(
                    x.clamp(pane.left(), (pane.right() - width).max(pane.left())),
                    y.clamp(pane.top(), (pane.bottom() - height).max(pane.top())),
                );
                let mut overlay = field.w(width).h(height).into_any_element();
                overlay.layout_as_root(
                    size(
                        AvailableSpace::Definite(width),
                        AvailableSpace::Definite(height),
                    ),
                    window,
                    cx,
                );
                window.defer_draw(overlay, origin, 1, Some(viewport));
            },
            |_, _, _, _| {},
        )
        .size_full();
        anchor.child(floating)
    }
}

/// Soft breaks are positions in the original string. Keep all spaces with
/// their preceding word so pointer selection and IME offsets remain lossless.
pub(super) fn wrapped_lines(text: &str, width: f32, scale: f32) -> Vec<std::ops::Range<usize>> {
    let Some(mut measure) = Measurer::new(scale) else {
        return one_line(text);
    };
    let mut lines = Vec::new();
    let mut start = 0;
    loop {
        let tail = &text[start..];
        let split = measure.line_end(tail, width);
        if split >= tail.len() || split == 0 {
            lines.push(start..text.len());
            break;
        }
        let end = list_text::next_line(text, start + split);
        lines.push(start..end);
        if end == text.len() {
            break;
        }
        start = end;
    }
    lines
}

pub(super) fn one_line(text: &str) -> Vec<std::ops::Range<usize>> {
    std::iter::once(0..text.len()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn word_wrapping_preserves_every_editable_character() {
        let text = format!(
            "0001 Folder item with a long name ({}).txt",
            "Notes for design review ".repeat(6)
        );
        for (width, expected) in [
            (
                68.,
                &[
                    0, 12, 24, 34, 45, 52, 59, 69, 76, 83, 93, 100, 107, 117, 124, 131, 141, 148,
                    155, 165, 172,
                ][..],
            ),
            (99., &[0, 17, 34, 52, 69, 83, 100, 117, 131, 148, 165][..]),
            (244., &[0, 45, 89, 131, 172][..]),
        ] {
            let lines = wrapped_lines(&text, width, 2.);
            assert_eq!(lines.iter().map(|r| r.start).collect::<Vec<_>>(), expected);
            assert_eq!(
                lines.into_iter().map(|r| &text[r]).collect::<String>(),
                text
            );
        }
    }
    #[test]
    fn empty_lines_and_oversized_graphemes_stay_editable() {
        let blank = wrapped_lines("", 1., 1.);
        assert_eq!(blank.len(), 1);
        assert_eq!(blank[0], 0..0);
        let text = "e\u{301}🧑‍💻  名";
        assert_eq!(
            wrapped_lines(text, 1., 1.)
                .into_iter()
                .map(|r| &text[r])
                .collect::<Vec<_>>(),
            ["e\u{301}", "🧑‍💻  ", "名"]
        );
        let text = "A \u{301}B";
        assert_eq!(
            wrapped_lines(text, 1., 1.)
                .into_iter()
                .map(|r| &text[r])
                .collect::<Vec<_>>(),
            ["A", " \u{301}", "B"]
        );
    }
}
