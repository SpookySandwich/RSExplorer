//! A measured, virtualized panel. The outer pass sees the exact viewport after
//! layout. The inner pass asks for just the children inside the current clip,
//! including the partial items at both edges.
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, IntoElement, Pixels, ScrollHandle, Styled, Window,
    canvas, point, px, size,
};

/// Mount a child whose layout depends on the actual viewport. The same
/// element participates in dispatch, prepaint and paint on this frame.
pub(crate) fn measured(
    build: impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) -> AnyElement + 'static,
) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let mut panel = build(bounds, window, cx);
            let available = size(
                AvailableSpace::Definite(bounds.size.width),
                AvailableSpace::Definite(bounds.size.height),
            );
            panel.prepaint_as_root(bounds.origin, available, window, cx);
            panel
        },
        |_, mut panel, window, cx| panel.paint(window, cx),
    )
    .flex_1()
    .min_w_0()
    .min_h_0()
    .w_full()
}

pub(crate) fn visible(
    width: impl Into<gpui::Length>,
    height: Pixels,
    build: impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) -> Vec<(Bounds<Pixels>, AnyElement)>
    + 'static,
) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let clip = window.content_mask().bounds.intersect(&bounds);
            let area = Bounds::new(clip.origin - bounds.origin, clip.size);
            let mut children = build(area, window, cx);
            for (rect, child) in &mut children {
                let available = size(
                    AvailableSpace::Definite(rect.size.width),
                    AvailableSpace::Definite(rect.size.height),
                );
                child.prepaint_as_root(bounds.origin + rect.origin, available, window, cx);
            }
            children
        },
        |_, children, window, cx| {
            for (_, mut child) in children {
                child.paint(window, cx);
            }
        },
    )
    .flex_none()
    .w(width.into())
    .h(height)
}

/// Fixed-height rows embedded in an otherwise free-form scroll container.
/// Coordinates used by paint and keyboard reveal are relative to the same
/// child, even if the preceding controls change size or wrap.
#[derive(Clone, Copy)]
pub(crate) struct Rows {
    pub first: usize,
    pub count: usize,
    pub pitch: Pixels,
}

impl Rows {
    pub fn height(self) -> Pixels {
        self.pitch * self.count as f32
    }

    pub fn visible(self, area: Bounds<Pixels>) -> std::ops::Range<usize> {
        let row = |y: Pixels| f32::from(y) / f32::from(self.pitch);
        let start = (row(area.top()).floor() as usize).min(self.count);
        let end = if area.size.height > px(0.) {
            (row(area.bottom()).ceil() as usize).clamp(start, self.count)
        } else {
            start
        };
        self.first + start..self.first + end
    }

    pub fn bounds(self, index: usize, width: Pixels) -> Bounds<Pixels> {
        Bounds::new(
            point(px(0.), self.pitch * (index - self.first) as f32),
            size(width, self.pitch),
        )
    }

    fn frame(self, index: usize, mut slot: Bounds<Pixels>) -> Bounds<Pixels> {
        slot.origin.y += self.bounds(index, px(0.)).top();
        slot.size.height = self.pitch;
        slot
    }

    /// Go to the last complete row in the travel direction. If that row
    /// already holds focus, advance a viewport and repeat the same test.
    /// A partial row outside the leading edge belongs to the next page.
    pub(crate) fn page(
        self,
        top: Pixels,
        view: Pixels,
        cursor: Option<usize>,
        forward: bool,
    ) -> Option<usize> {
        if self.count == 0 || self.pitch <= px(0.) || view <= px(0.) {
            return None;
        }
        let relative = cursor
            .and_then(|i| i.checked_sub(self.first))
            .map(|i| i as i64);
        let at = |boundary: Pixels| {
            let r = f32::from(boundary - top) / f32::from(self.pitch);
            if forward {
                r.floor() as i64 - 1
            } else {
                r.ceil() as i64
            }
        };
        let mut index = at(if forward { view } else { px(0.) });
        if forward && index <= relative.unwrap_or(-1) {
            index = at(view * 2.).max(relative.map_or(0, |i| i + 1));
        } else if !forward
            && let Some(i) = relative
            && index >= i
        {
            index = at(-view).min(i - 1);
        }
        if index < 0 && !forward {
            None
        } else {
            Some(self.first + (index.max(0) as usize).min(self.count - 1))
        }
    }

    /// The ScrollHandle stores unscrolled bounds for each direct child.
    /// Scroll to a row inside one of them using the least movement.
    pub fn reveal(self, handle: &ScrollHandle, child: usize, index: usize, margin: Pixels) -> bool {
        let Some(slot) = handle.bounds_for_item(child) else {
            return false;
        };
        let bounds = handle.bounds();
        if bounds.size.height <= px(0.) || slot.size.height != self.height() {
            return false;
        }
        crate::scroll_focus::reveal(handle, self.frame(index, slot), margin);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_use_half_open_intervals_and_include_partial_edges() {
        let rows = Rows {
            first: 8,
            count: 20_000,
            pitch: px(44.),
        };
        let visible = |y, height| {
            rows.visible(Bounds::new(
                point(px(0.), px(y)),
                size(px(360.), px(height)),
            ))
        };
        assert_eq!(visible(-12., 10.), 8..8);
        assert_eq!(visible(0., 88.), 8..10);
        assert_eq!(visible(43.75, 44.5), 8..11);
        assert_eq!(visible(87.75, 0.), 9..9);
        assert_eq!(visible(879_998., 320.), 20_007..20_008);
        assert_eq!(visible(880_000., 320.), 20_008..20_008);
    }

    #[test]
    fn paging_uses_the_visible_edge_before_it_advances_a_viewport() {
        let rows = Rows {
            first: 14,
            count: 120,
            pitch: px(44.),
        };
        let page = |y: f32, cursor: usize, down| {
            rows.page(px(y), px(539.), Some(rows.first + cursor), down)
                .map(|n| n - rows.first)
        };
        assert_eq!(rows.page(px(539.), px(539.), None, true), Some(14 + 11));
        assert_eq!(page(474., 0, true), Some(12));
        assert_eq!(page(-1154., 36, true), Some(37));
        assert_eq!(page(-1154., 37, true), Some(49));
        assert_eq!(page(-1154., 37, false), Some(27));
        assert_eq!(page(-1154., 27, false), Some(14));
        assert_eq!(page(474., 0, false), None);
        assert_eq!(page(-4762., 119, true), Some(119));
    }

    #[test]
    fn reveal_takes_the_preceding_sections_into_account() {
        let rows = Rows {
            first: 7,
            count: 200,
            pitch: px(44.),
        };
        let slot = Bounds::new(point(px(0.), px(269.)), size(px(640.), rows.height()));
        assert_eq!(rows.frame(7, slot).top(), px(269.));
        assert_eq!(rows.frame(8, slot).top(), px(313.));
        assert_eq!(rows.frame(206, slot).bottom(), slot.bottom());
        assert_eq!(rows.frame(206, slot).size.height, px(44.));
    }
}
