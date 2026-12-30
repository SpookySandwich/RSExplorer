//! One binding per enabled item. Both the visible labels and the key
//! handler use this frame's bindings, including any newly added rows.
use super::{Controller, Item, Style};
use crate::fluent::Theme;
use gpui::{
    App, AvailableSpace, Bounds, Div, IntoElement, ParentElement, Pixels, Size, Stateful, Styled,
    Task, Window, canvas, div, point, px, rgb, size,
};
use std::{rc::Rc, time::Duration};

/// Exists only during keyboard invocation. Arrows or pointer navigation
/// return to ordinary menu focus, even when a reveal was already queued.
#[derive(Default)]
pub(super) struct State {
    pub prefix: Option<char>,
    visible: bool,
    reveal: Option<Task<()>>,
}

impl State {
    pub fn show(&mut self, controller: &Controller, window: &Window, cx: &App) -> bool {
        if !self.visible && self.reveal.is_none() {
            let weak = Rc::downgrade(&controller.0);
            self.reveal = Some(window.spawn(cx, async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let Some(session) = weak.upgrade() else {
                    return;
                };
                if let Some(keys) = session.borrow_mut().access.as_mut() {
                    keys.visible = true;
                }
                let _ = cx.update(|window, _| window.refresh());
            }));
        }
        self.visible || self.prefix.is_some()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Match {
    Prefix(char),
    Item(usize),
    Miss,
}

#[derive(Clone, Copy)]
struct Binding {
    index: usize,
    letter: char,
    digit: Option<char>,
}

#[derive(Default)]
pub(super) struct Keys {
    bindings: Vec<Binding>,
    prefix: Option<char>,
}

impl Keys {
    pub fn for_items<A>(items: &[Item<A>], prefix: Option<char>) -> Self {
        // The quick-action strip always gets the earlier numbers, even
        // when it is visually below the list in an upward-opening popup.
        let mut bindings = Vec::new();
        for strip in [true, false] {
            for (index, item) in items.iter().enumerate() {
                if item.enabled
                    && item.quick == strip
                    && let Some(key) = item.access
                {
                    bindings.push(Binding {
                        index,
                        letter: key.to_ascii_uppercase(),
                        digit: None,
                    });
                }
            }
        }
        // Shell providers can return arbitrary accelerators. Never reuse
        // a bare letter if a group outgrows the available digits.
        let mut counts = std::collections::BTreeMap::<char, (u32, u32)>::new();
        for key in &bindings {
            counts.entry(key.letter).or_default().0 += 1;
        }
        bindings.retain_mut(|key| {
            let (total, next) = counts.get_mut(&key.letter).unwrap();
            if *total == 1 {
                return true;
            }
            *next += 1;
            key.digit = char::from_digit(*next, 10);
            key.digit.is_some()
        });
        Self { bindings, prefix }
    }

    pub fn press(&self, ch: char) -> Match {
        let ch = ch.to_ascii_uppercase();
        for binding in &self.bindings {
            if let Some(prefix) = self.prefix {
                if binding.letter == prefix && binding.digit == Some(ch) {
                    return Match::Item(binding.index);
                }
            } else if binding.letter == ch {
                return if binding.digit.is_some() {
                    Match::Prefix(ch)
                } else {
                    Match::Item(binding.index)
                };
            }
        }
        Match::Miss
    }

    fn label(&self, index: usize) -> Option<String> {
        let binding = self.bindings.iter().find(|b| b.index == index)?;
        if let Some(prefix) = self.prefix {
            return (binding.letter == prefix)
                .then_some(binding.digit?)
                .map(|c| c.to_string());
        }
        let mut label = binding.letter.to_string();
        label.extend(binding.digit);
        Some(label)
    }

    /// The keys to press for a row, as Windows tells them: "Alt, T", or "Alt, T, 1" where more
    /// than one row has the letter.
    pub fn spoken(&self, index: usize) -> Option<String> {
        let binding = self.bindings.iter().find(|b| b.index == index)?;
        let digit = binding.digit.map(|digit| format!(", {digit}"));
        Some(format!(
            "Alt, {}{}",
            binding.letter,
            digit.unwrap_or_default()
        ))
    }

    pub fn badge(
        &self,
        row: Stateful<Div>,
        index: usize,
        quick: bool,
        style: Style,
        theme: Theme,
        projection: Option<&super::desktop::Projection>,
    ) -> Stateful<Div> {
        let Some(label) = self.label(index) else {
            return row;
        };
        let projection = projection.cloned();
        let (background, foreground) = theme.access_key_colors();
        let badge = div()
            .h(px(24.))
            .px(px(4.))
            .flex()
            .items_center()
            .font(crate::text_mode::control_font())
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(rgb(foreground))
            .bg(rgb(background))
            .child(label);
        row.child(
            canvas(
                move |target, window, cx| {
                    // Deferred children escape the scrolling clip. Only attach
                    // badges to rows whose centers are still in the visible list.
                    if !window.content_mask().bounds.contains(&target.center()) {
                        return;
                    }
                    let mut badge = crate::text_mode::grayscale_text(badge).into_any_element();
                    let extent = badge.layout_as_root(
                        size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
                        window,
                        cx,
                    );
                    let (screen, offset) = projection
                        .as_ref()
                        .map(|p| (p.screen, p.offset))
                        .unwrap_or_else(|| (window.viewport_size(), Default::default()));
                    let target = Bounds::new(target.origin + offset, target.size);
                    let bounds =
                        badge_bounds(target, extent, screen, quick, style, window.scale_factor());
                    if let Some(p) = projection {
                        p.badge(bounds);
                    }
                    window.defer_draw(badge, bounds.origin - offset, 3, None);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }
}

/// Position key hints against the work area. Relative anchors in a tight
/// popup would otherwise flip every hint back onto its own command.
fn badge_bounds(
    row: Bounds<Pixels>,
    extent: Size<Pixels>,
    screen: Size<Pixels>,
    quick: bool,
    style: Style,
    scale: f32,
) -> Bounds<Pixels> {
    let snap = |value: Pixels| px((f32::from(value) * scale).round() / scale);
    let limit = |pos: Pixels, available: Pixels, span: Pixels| {
        // The outer border of the hint window occupies one DIP. Keep the
        // hint adjacent to its command even at a work-area edge.
        let end = (available - span).max(px(0.));
        let inset = px(1.).min(end * 0.5);
        snap(pos).clamp(inset, end - inset)
    };
    let (x, y) = if quick {
        (
            row.center().x - extent.width / 2.,
            row.top() - px(1.) - extent.height,
        )
    } else {
        (
            row.right() + px(1.),
            row.top() + px(if style == Style::Cascade { 2. } else { 4. }),
        )
    };
    Bounds::new(
        point(
            limit(x, screen.width, extent.width),
            limit(y, screen.height, extent.height),
        ),
        extent,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_stay_on_the_same_side_at_monitor_edges() {
        let extent = size(px(18.), px(24.));
        let screen = size(px(1920.), px(1032.));
        let toolbar = Bounds::new(point(px(60.), px(10.)), size(px(65.), px(48.)));
        let quick = badge_bounds(toolbar, extent, screen, true, Style::Context, 1.);
        assert_eq!(quick.origin, point(px(84.), px(1.)));
        let row = Bounds::new(point(px(1600.), px(89.)), size(px(314.), px(32.)));
        let right = badge_bounds(row, extent, screen, false, Style::Context, 1.);
        assert_eq!(right.origin, point(px(1901.), px(93.)));
        let tiny = badge_bounds(row, extent, size(px(9.), px(7.)), false, Style::Context, 1.);
        assert_eq!(tiny.origin, point(px(0.), px(0.)));
    }

    #[test]
    fn bindings_follow_enabled_commands_and_their_current_indices() {
        let mut commands = vec![
            Item::action("One", ()).access_key(Some('w')),
            Item::action("Unavailable", ())
                .access_key(Some('W'))
                .enabled(false),
            Item::action("Third", ()).access_key(Some('V')),
        ];
        let keys = Keys::for_items(&commands, None);
        assert_eq!(keys.press('W'), Match::Item(0));
        assert_eq!(keys.label(1), None);
        commands.insert(2, Item::action("Late", ()).access_key(Some('W')));
        let keys = Keys::for_items(&commands, None);
        assert_eq!(keys.press('w'), Match::Prefix('W'));
        assert_eq!(keys.label(0).as_deref(), Some("W1"));
        assert_eq!(keys.label(2).as_deref(), Some("W2"));
        assert_eq!(keys.spoken(2).as_deref(), Some("Alt, W, 2"));
        assert_eq!(keys.spoken(3).as_deref(), Some("Alt, V"));
        assert_eq!(keys.spoken(1), None);
        assert_eq!(keys.press('v'), Match::Item(3));
        let suffix = Keys::for_items(&commands, Some('W'));
        assert_eq!(suffix.label(0).as_deref(), Some("1"));
        assert_eq!(suffix.label(3), None);
        assert_eq!(suffix.press('2'), Match::Item(2));
        assert_eq!(suffix.press('3'), Match::Miss);
        assert_eq!(suffix.press('v'), Match::Miss);
    }

    #[test]
    fn turning_the_menu_upward_keeps_the_quick_action_first() {
        let commands = [
            Item::action("Row", ()).access_key(Some('T')),
            Item::action("Quick", ()).access_key(Some('T')).quick(),
        ];
        let keys = Keys::for_items(&commands, None);
        assert_eq!(keys.label(1).as_deref(), Some("T1"));
        assert_eq!(keys.label(0).as_deref(), Some("T2"));
        assert_eq!(keys.press('T'), Match::Prefix('T'));
    }
}
