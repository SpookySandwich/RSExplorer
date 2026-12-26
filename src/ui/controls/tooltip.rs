//! An ordinary hover tip and a drag tip share the same text metrics.
use crate::fluent::Theme;
use gpui::{
    Anchor, AnyElement, AnyView, App, AppContext, AvailableSpace, Bounds, Context, FocusHandle,
    GlobalElementId, IntoElement, ParentElement, Pixels, Render, RenderOnce, SharedString, Styled,
    Window, anchored, canvas, deferred, div, point, px, rgb, size,
};
use std::time::Instant;

fn caption(label: &str, shortcut: &str) -> SharedString {
    if shortcut.is_empty() {
        SharedString::from(label.to_owned())
    } else {
        SharedString::from(format!("{label} ({shortcut})"))
    }
}

pub(crate) fn tooltip(label: &str, shortcut: &str, cx: &mut App) -> AnyView {
    cx.new(|_| Tooltip(caption(label, shortcut))).into()
}

/// A key-focused button has no pointer to attach a hover tip to. Keep both
/// timer and content on the active element so changing focus cancels its tip.
#[derive(IntoElement)]
pub(crate) struct KeyTip {
    pub label: SharedString,
    pub shortcut: &'static str,
    /// Menu rows use roving focus owned by their menu.
    pub focus: Option<FocusHandle>,
}

impl RenderOnce for KeyTip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let anchor = div().absolute().inset_0();
        if !window.last_input_was_keyboard()
            || self
                .focus
                .as_ref()
                .is_some_and(|focus| !focus.is_focused(window))
        {
            return anchor;
        }
        let visible = window.use_state(cx, |_, cx| {
            cx.spawn(async move |state, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(500))
                    .await;
                let _ = state.update(cx, |visible: &mut bool, cx| {
                    *visible = true;
                    cx.notify();
                });
            })
            .detach();
            false
        });
        if !*visible.read(cx) {
            return anchor;
        }
        let text = caption(&self.label, self.shortcut);
        anchor.child(
            canvas(
                move |target, window, _| {
                    if window.content_mask().bounds.contains(&target.center()) {
                        window.with_element_state(
                            &GlobalElementId::default(),
                            |_: Option<Slot>, _| {
                                (
                                    (),
                                    Slot(Some(Shown {
                                        text,
                                        target,
                                        refreshed: true,
                                        exit: None,
                                    })),
                                )
                            },
                        );
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }
}

/// A window shows one keyboard hint. Keep its last position in window
/// element state for the short exit after a button or whole submenu goes
/// away. No retained view, command closure or pointer target survives.
#[derive(Default)]
struct Slot(Option<Shown>);

struct Shown {
    text: SharedString,
    target: Bounds<Pixels>,
    refreshed: bool,
    exit: Option<Instant>,
}

impl Shown {
    fn opacity(&mut self, now: Instant, motion: bool) -> f32 {
        if std::mem::take(&mut self.refreshed) {
            return 1.;
        }
        if !motion {
            return 0.;
        }
        let elapsed = now.saturating_duration_since(*self.exit.get_or_insert(now));
        (1. - elapsed.as_secs_f32() / 0.167).clamp(0., 1.)
    }
}

/// Prepaint after buttons, including those inside deferred flyouts.
pub(crate) fn layer() -> impl IntoElement {
    deferred(
        canvas(
            |_, window, cx| {
                window.with_element_state(
                    &GlobalElementId::default(),
                    |previous: Option<Slot>, window| {
                        let mut slot = previous.unwrap_or_default();
                        if let Some(tip) = &mut slot.0 {
                            let opacity = tip.opacity(Instant::now(), !cx.reduce_motion());
                            if opacity <= 0. {
                                slot.0 = None;
                            } else {
                                if tip.exit.is_some() {
                                    window.request_animation_frame();
                                }
                                let body =
                                    tooltip_body(tip.text.clone(), Theme::for_window(window));
                                let hint = anchored()
                                    .attach(tip.target, Anchor::TopCenter)
                                    .anchor(Anchor::BottomCenter)
                                    .offset(point(px(-1.), px(-15.)))
                                    .snap_to_window()
                                    .child(div().opacity(opacity).child(body));
                                defer_hint(hint, 4, window, cx);
                            }
                        }
                        ((), slot)
                    },
                );
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_0(),
    )
    .with_priority(4)
}

/// Put a label in window coordinates using its owner's measured bounds.
/// Drawing outside a row must not change that row's layout or hit-test area.
pub(super) fn defer_hint(
    hint: impl IntoElement,
    priority: usize,
    window: &mut Window,
    cx: &mut App,
) {
    let mut element = hint.into_any_element();
    element.layout_as_root(
        size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
        window,
        cx,
    );
    window.defer_draw(element, Default::default(), priority, None);
}

struct Tooltip(SharedString);

impl Render for Tooltip {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        tooltip_body(self.0.clone(), Theme::for_window(window))
    }
}

/// Explorer's tooltip, as XAML draws it: a 12-point label in grayscale on the flyout fill, nine
/// points from the sides and seven from the top, inside a dark one-point edge. The drag's own tip
/// under the pointer is the same box, so both are built here.
pub(crate) fn tooltip_body(text: SharedString, theme: Theme) -> AnyElement {
    crate::text_mode::grayscale_text(
        div()
            .max_w(px(320.))
            .px(px(8.))
            .py(px(6.5))
            .font(crate::text_mode::control_font())
            .text_size(px(crate::text_mode::CAPTION_SIZE))
            .line_height(px(16.))
            .rounded(px(4.))
            .border_1()
            .border_color(gpui::rgba(0x00000033))
            .text_color(rgb(theme.text))
            .bg(rgb(theme.toolbar))
            .relative()
            .child(text)
            .child(
                // The edge lies outside the box that children are placed in.
                div()
                    .absolute()
                    .top(px(-1.))
                    .left(px(-1.))
                    .right(px(-1.))
                    .bottom(px(-1.))
                    .child(crate::native_view::cover("tooltip-over", 4., false)),
            ),
    )
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_is_timed_from_focus_loss_and_respects_reduced_motion() {
        let mut tip = Shown {
            text: "Copy".into(),
            target: Bounds::default(),
            refreshed: true,
            exit: None,
        };
        let show = Instant::now();
        let leave = show + std::time::Duration::from_secs(2);
        assert_eq!(tip.opacity(show, true), 1.);
        assert_eq!(tip.opacity(leave, true), 1.);
        let half = tip.opacity(leave + std::time::Duration::from_millis(83), true);
        assert!((0.49..0.51).contains(&half));
        assert_eq!(
            tip.opacity(leave + std::time::Duration::from_millis(167), true),
            0.
        );
        tip.refreshed = true;
        assert_eq!(tip.opacity(leave, false), 1.);
        assert_eq!(tip.opacity(leave, false), 0.);
    }
}
