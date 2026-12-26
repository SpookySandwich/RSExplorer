//! Linger just inside a scrolling surface while carrying files to reach
//! destinations outside the current viewport. Use the scroller's live clip
//! and offset, including List view's horizontal axis.

use super::Hovering;
use gpui::{
    App, EntityId, MouseButton, MouseMoveEvent, Pixels, PlatformInput, Point, ScrollHandle, Window,
    point, px,
};
use std::time::{Duration, Instant};

const EDGE: f32 = 28.;
const INITIAL: Duration = Duration::from_millis(180);
const TICK: Duration = Duration::from_millis(32);

fn delta(at: f32, length: f32) -> f32 {
    let edge = EDGE.min(length * 0.25);
    let distance = at.min(length - at);
    if distance < 0. || distance >= edge {
        return 0.;
    }
    let speed = 2. + 24. * (1. - distance / edge).powi(2);
    if at < edge { -speed } else { speed }
}

fn next(
    scroll: &ScrollHandle,
    horizontal: bool,
    content_height: Option<f32>,
    pointer: Point<Pixels>,
) -> Option<Point<Pixels>> {
    let bounds = scroll.bounds();
    if !bounds.contains(&pointer) {
        return None;
    }
    let offset = scroll.offset();
    let (at, length, current, reach) = if horizontal {
        (
            pointer.x - bounds.left(),
            bounds.size.width,
            offset.x,
            scroll.max_offset().x,
        )
    } else {
        let reach = content_height
            .map(|height| px(height) - bounds.size.height)
            .unwrap_or_else(|| scroll.max_offset().y);
        (
            pointer.y - bounds.top(),
            bounds.size.height,
            offset.y,
            reach,
        )
    };
    let step = delta(at.into(), length.into());
    if step == 0. || reach <= px(0.) {
        return None;
    }
    let target = (current - px(step)).clamp(-reach, px(0.));
    if target == current {
        return None;
    }
    Some(if horizontal {
        point(target, offset.y)
    } else {
        point(offset.x, target)
    })
}

pub(crate) fn edge_scroll(
    owner: EntityId,
    scroll: &ScrollHandle,
    horizontal: bool,
    height: Option<f32>,
) -> impl Fn(&MouseMoveEvent, &mut Window, &mut App) + use<> {
    let scroll = scroll.clone();
    move |event, window, cx| {
        let Some(hover) = cx.try_global::<Hovering>() else {
            return;
        };
        if !hover.right && !cx.has_active_drag() {
            return;
        }
        let moving = hover.edge.is_some_and(|(view, _)| view == owner);
        if next(&scroll, horizontal, height, event.position).is_none() {
            if moving {
                cx.default_global::<Hovering>().edge = None;
            }
            return;
        }
        if moving {
            return;
        }
        let token = (owner, Instant::now());
        cx.default_global::<Hovering>().edge = Some(token);
        let scroll = scroll.clone();
        window
            .spawn(cx, async move |cx| {
                cx.background_executor().timer(INITIAL).await;
                let mut refresh_target = false;
                loop {
                    let scrolling = cx
                        .update(|window, cx| {
                            let Some(hover) = cx
                                .try_global::<Hovering>()
                                .filter(|h| h.edge == Some(token))
                            else {
                                return false;
                            };
                            if !hover.right && !cx.has_active_drag() {
                                cx.default_global::<Hovering>().edge = None;
                                return false;
                            }
                            let position = window.mouse_position();
                            // The pointer stayed still but the row below it changed.
                            // Native OLE sessions have their own periodic DragOver.
                            if refresh_target && hover.source.is_some() {
                                let button = if hover.right {
                                    MouseButton::Right
                                } else {
                                    MouseButton::Left
                                };
                                let modifiers = window.modifiers();
                                window.dispatch_event(
                                    PlatformInput::MouseMove(MouseMoveEvent {
                                        position,
                                        pressed_button: Some(button),
                                        modifiers,
                                    }),
                                    cx,
                                );
                                if cx.default_global::<Hovering>().edge != Some(token) {
                                    return false;
                                }
                            }
                            let Some(offset) = next(&scroll, horizontal, height, position) else {
                                cx.default_global::<Hovering>().edge = None;
                                return false;
                            };
                            scroll.set_offset(offset);
                            window.refresh();
                            true
                        })
                        .unwrap_or(false);
                    if !scrolling {
                        break;
                    }
                    refresh_target = true;
                    cx.background_executor().timer(TICK).await;
                }
            })
            .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::delta;
    #[test]
    fn scrolling_starts_inside_each_edge_and_speeds_up_near_the_limit() {
        assert_eq!(delta(-1., 800.), 0.);
        assert_eq!(delta(801., 800.), 0.);
        assert_eq!(delta(400., 800.), 0.);
        assert!(delta(0., 800.) < delta(9., 800.) && delta(9., 800.) < 0.);
        assert_eq!(delta(9., 800.), -delta(791., 800.));
        assert_eq!(delta(12., 24.), 0.);
    }
}
