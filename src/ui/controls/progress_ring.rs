//! The ring XAML turns while it does not know how long something takes.
use gpui::{IntoElement, Styled, Window, canvas, point, px};
use std::{f32::consts::TAU, time::Instant};

const PERIOD: f32 = 2.;

/// Where the arc begins and how long it is, in turns, `at` of the way through a period. It grows
/// to half a circle in the first half and shrinks to nothing in the second, turning faster.
fn arc(at: f32) -> (f32, f32) {
    if at < 0.5 {
        (at * 2.5, at)
    } else {
        let rest = at - 0.5;
        (1.25 + rest * 3.5 + rest, 0.5 - rest)
    }
}

pub(crate) fn small(
    color: gpui::Rgba,
    window: &mut Window,
    cx: &mut gpui::App,
) -> impl IntoElement {
    let started = window.use_keyed_state("tab-progress", cx, |_, _| Instant::now());
    let (start, length) = if cx.reduce_motion() {
        (0., 0.5)
    } else {
        arc((started.read(cx).elapsed().as_secs_f32() / PERIOD).fract())
    };
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            let center = bounds.center();
            let radius = px(7.);
            let at = |turns: f32| {
                let angle = (turns - 0.25) * TAU;
                center + point(radius * angle.cos(), radius * angle.sin())
            };
            if length > 0.002 {
                let mut arc = gpui::PathBuilder::stroke(px(1.5));
                arc.move_to(at(start));
                arc.arc_to(
                    point(radius, radius),
                    px(0.),
                    false,
                    true,
                    at(start + length.min(0.499)),
                );
                if let Ok(path) = arc.build() {
                    window.paint_path(path, color);
                }
            }
            if !cx.reduce_motion() {
                window.request_animation_frame();
            }
        },
    )
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::arc;

    #[test]
    fn the_arc_grows_to_half_a_circle_and_ends_three_turns_later() {
        assert_eq!(arc(0.), (0., 0.));
        assert_eq!(arc(0.25), (0.625, 0.25));
        assert_eq!(arc(0.5), (1.25, 0.5));
        let (start, length) = arc(1.);
        assert_eq!((start, length), (3.5, 0.));
        // The end of the arc is where the next period begins it, half a turn on.
        assert_eq!(start + length - 0.5, 3.);
    }
}
