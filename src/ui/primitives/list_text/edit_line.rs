//! A Windows edit control uses unkerned character positions. Share the
//! shell label's font, GDI textures and bounded cache. Shaped scripts and
//! IME preedit stay with the platform text shaper in the input control.
use super::{BLEED, Key, ascii, fitted, with_metrics};
use crate::fluent::Theme;
use gpui::{App, Bounds, Pixels, Point, SharedString, Window, point, px};

pub(crate) struct EditLine {
    text: SharedString,
    positions: Vec<Pixels>,
}

impl EditLine {
    pub(crate) fn new(text: &SharedString, scale: f32) -> Option<Self> {
        if text.is_empty() || !text.is_ascii() || text.len() > 4096 {
            return None;
        }
        let mut positions = Vec::with_capacity(text.len() + 1);
        positions.push(px(0.));
        let width = with_metrics(12., scale, |m| {
            ascii::advances(m.surface.0, m.surface.3, text, false, |_, x| {
                positions.push(px(x as f32 / scale));
            })
        })?;
        (width <= 8192).then(|| Self {
            text: text.clone(),
            positions,
        })
    }

    pub(crate) fn x_for_index(&self, index: usize) -> Pixels {
        self.positions[index.min(self.text.len())]
    }

    pub(crate) fn closest_index_for_x(&self, x: Pixels) -> usize {
        let next = self.positions.partition_point(|p| *p < x);
        if next == 0 || next == self.positions.len() {
            return next.min(self.text.len());
        }
        if x - self.positions[next - 1] < self.positions[next] - x {
            next - 1
        } else {
            next
        }
    }

    /// Split at selection boundaries after measuring the complete line.
    /// Moving the caret reuses the same texture for each system brush.
    pub(crate) fn paint(
        &self,
        origin: Point<Pixels>,
        bounds: Bounds<Pixels>,
        selected: Option<Bounds<Pixels>>,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let scale = window.scale_factor();
        let theme = Theme::for_window(window);
        let palette = theme.edit_palette();
        let mut span = |start: Pixels, end: Pixels, ink, paper| {
            if end <= start {
                return true;
            }
            let key = Key {
                text: self.text.clone(),
                nominal: true,
                height: (12. * scale).round() as i32,
                ink,
                paper,
            };
            let Some((image, _)) = fitted(&key, f32::MAX, scale, false, cx) else {
                return false;
            };
            let clip =
                Bounds::from_corners(point(start, bounds.top()), point(end, bounds.bottom()));
            image.paint(
                point(origin.x - px(BLEED as f32 / scale), origin.y),
                clip,
                window,
            )
        };
        if let Some(sel) = selected {
            span(bounds.left(), sel.left(), theme.text, palette.fill)
                && span(
                    sel.left(),
                    sel.right(),
                    palette.on_highlight,
                    palette.highlight,
                )
                && span(sel.right(), bounds.right(), theme.text, palette.fill)
        } else {
            span(bounds.left(), bounds.right(), theme.text, palette.fill)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_character_edge_round_trips_at_each_scale() {
        for scale in [1., 1.25, 1.5, 1.75, 2., 2.5] {
            for text in ["Beta folder", "AVATAR.txt", "notes.txt", "  Report.docx "] {
                let line = EditLine::new(&text.into(), scale).unwrap();
                for at in 0..=text.len() {
                    let x = line.x_for_index(at);
                    assert_eq!(line.closest_index_for_x(x), at);
                    assert_eq!(line.closest_index_for_x(x + px(0.25)), at);
                    assert_eq!(line.closest_index_for_x(x - px(0.25)), at);
                    assert_eq!(x, px(super::super::nominal_width(&text[..at], scale)));
                }
            }
        }
        for text in ["", "hello\tworld", "e\u{301}", "名", "👩‍💻"] {
            assert!(EditLine::new(&text.into(), 1.).is_none());
        }
    }
}
