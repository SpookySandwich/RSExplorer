//! One top-edge reveal for a stack of bars. Keep the controls mounted while
//! retracted so Tab traversal, access keys and nested flyouts keep their focus
//! scopes. The content below never changes size while the pointer crosses a bar.
use gpui::{
    AnyElement, InteractiveElement, IntoElement, ParentElement, Styled, Window, deferred, div, px,
};
use std::time::{Duration, Instant};

const SHOW: Duration = Duration::from_millis(150);
const HIDE: Duration = Duration::from_millis(105);

#[derive(Clone, Copy, Default)]
pub(crate) struct Placement(Option<f32>);

impl Placement {
    pub fn below(self, height: f32) -> Self {
        Self(self.0.map(|offset| offset + height))
    }

    pub fn wrap(self, bar: impl IntoElement) -> AnyElement {
        match self.0 {
            None => bar.into_any_element(),
            Some(y) => deferred(
                div()
                    .absolute()
                    .left_0()
                    .top(px(y))
                    .w_full()
                    .occlude()
                    .child(bar)
                    .child(crate::native_view::cover(
                        ("bar-over", y as usize),
                        0.,
                        false,
                    )),
            )
            .into_any_element(),
        }
    }
}

#[derive(Default)]
pub(crate) struct TopEdge {
    hover: bool,
    progress: f32,
    last: Option<Instant>,
}

impl TopEdge {
    /// No pointer capture. In particular, rubber-banding up to the edge
    /// shouldn't reveal a bar over the items being selected.
    pub fn track(&mut self, y: Option<f32>, height: f32) -> bool {
        let reveal = y.is_some_and(|y| {
            y >= 0. && (y < 1. || (self.progress == 1. || self.hover) && y < height)
        });
        let changed = self.hover != reveal;
        self.hover = reveal;
        changed
    }

    /// Explorer's keyboard goes into its bars without bringing them into view. `hold` keeps
    /// those that the pointer has brought.
    pub fn layout(&mut self, height: f32, hold: bool, animate: bool, window: &Window) -> Placement {
        if !window.is_fullscreen() {
            *self = Self::default();
            return Placement::default();
        }
        let offset = self.advance(hold, animate, Instant::now());
        if self.last.is_some() {
            window.request_animation_frame();
        }
        Placement(Some(-(height * offset).round()))
    }

    fn advance(&mut self, hold: bool, animate: bool, now: Instant) -> f32 {
        let shown = self.hover || hold && self.progress > 0.;
        let target = if shown { 1. } else { 0. };
        if !animate || self.progress == target {
            self.last = None;
            self.progress = target;
        } else {
            let elapsed = self
                .last
                .replace(now)
                .map_or(0., |t| now.duration_since(t).as_secs_f32());
            self.progress = if shown {
                (self.progress + elapsed / SHOW.as_secs_f32()).min(1.)
            } else {
                (self.progress - elapsed / HIDE.as_secs_f32()).max(0.)
            };
            if self.progress == target {
                self.last = None;
            }
        }
        (1. - self.progress).powi(2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_edge_reverses_and_settles_without_idle_frames() {
        let mut bar = TopEdge::default();
        let start = Instant::now();
        assert!(!bar.track(Some(12.), 136.));
        assert!(bar.track(Some(0.), 136.));
        assert_eq!(bar.advance(false, true, start), 1.);
        assert!(!bar.track(Some(118.), 136.));
        let mid = start + SHOW / 2;
        assert_eq!(bar.advance(false, true, mid), 0.25);
        assert!(bar.track(Some(136.), 136.));
        assert_eq!(bar.advance(false, true, mid), 0.25);
        assert_eq!(bar.advance(false, true, mid + HIDE), 1.);
        assert!(bar.last.is_none());
        assert!(bar.last.is_none());
    }

    #[test]
    fn the_keyboard_keeps_bars_but_does_not_bring_them() {
        let mut bar = TopEdge::default();
        let start = Instant::now();
        assert_eq!(bar.advance(true, false, start), 1.);
        assert!(bar.track(Some(0.), 136.));
        assert_eq!(bar.advance(true, false, start), 0.);
        assert!(bar.track(Some(500.), 136.));
        assert_eq!(bar.advance(true, false, start), 0.);
        assert_eq!(bar.advance(false, false, start), 1.);
        assert_eq!(bar.advance(true, false, start), 1.);
    }
}
