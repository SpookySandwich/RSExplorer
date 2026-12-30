//! Match bounds belong to the same measured run as the filename. An
//! ellipsized or wrapped line exposes only its own visible byte range.
use std::ops::Range;

use gpui::{
    AnyElement, BorderStyle, Bounds, IntoElement, ParentElement, Styled, canvas, div, point, px,
    quad, rgb, size,
};

pub(super) struct Marks {
    pub ranges: Vec<Range<usize>>,
    pub colors: (u32, u32),
}

fn positions(text: &str, ranges: &[Range<usize>], em: f32, scale: f32) -> Vec<Range<f32>> {
    let measure = |i| super::measure_em(&text[..i], em, scale);
    ranges
        .iter()
        .filter_map(|range| {
            let end = range.end.min(text.len());
            if range.start >= end
                || !text.is_char_boundary(range.start)
                || !text.is_char_boundary(end)
            {
                return None;
            }
            let start = measure(range.start);
            let finish = measure(end);
            (finish > start).then_some(start..finish)
        })
        .collect()
}

impl Marks {
    pub fn wrap(
        self,
        ink: impl IntoElement,
        text: &str,
        em: f32,
        scale: f32,
        bias: f32,
    ) -> AnyElement {
        let spans = positions(text, &self.ranges, em, scale);
        if spans.is_empty() {
            return ink.into_any_element();
        }
        let (fill, border) = self.colors;
        let stroke = px(1. / scale);
        let inset = px((2. * scale).round() / scale);
        div()
            .relative()
            .flex_none()
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        for span in spans {
                            let left = px(span.start);
                            let right = px(span.end).min(bounds.size.width);
                            if left >= right {
                                continue;
                            }
                            let origin = bounds.origin + point(left - inset, px(bias));
                            let rect = Bounds::new(
                                origin,
                                size(right - left + inset * 2., bounds.size.height + px(1.)),
                            );
                            window.paint_quad(quad(
                                rect,
                                px(3. / scale),
                                rgb(fill),
                                stroke,
                                rgb(border),
                                BorderStyle::Solid,
                            ));
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(ink)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_suffixes_and_ellipsis_are_never_highlighted() {
        let text = "Ação";
        let partial = positions(text, &[0..1, 3..9, 6..14], 12., 2.);
        assert_eq!(partial.len(), 2);
        assert_eq!(partial[0].start, 0.);
        assert_eq!(partial[1].end, super::super::measure_em(text, 12., 2.));
        let split_codepoint = 2..4;
        assert!(positions(text, std::slice::from_ref(&split_codepoint), 12., 2.).is_empty());
    }
}
