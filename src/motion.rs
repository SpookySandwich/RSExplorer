//! Explorer's motion: the hover fills that arrive and leave over a few frames, and the
//! flyouts that grow into place and close a touch faster than they opened.

use std::{
    collections::HashSet,
    hash::{DefaultHasher, Hash, Hasher},
    time::Duration,
};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Bounds, ContentMask, Context, Div, Element,
    ElementId, Global, GlobalElementId, InspectorElementId, InteractiveElement, IntoElement,
    LayoutId, MouseButton, Pixels, Render, SpringAnimation, SpringConfig, SpringPlayback, Stateful,
    Styled, WeakEntity, Window, div, point, px, rgba,
};

/// A hover fill takes about an eighth of a second to arrive and leaves a little faster.
const HOVER_IN: Duration = Duration::from_millis(130);
const HOVER_OUT: Duration = Duration::from_millis(95);
/// How far past critical damping the hover spring is: enough that its fast mode dies at once
/// and the fill eases out like an exponential, as Explorer's does.
const HOVER_DAMPING_RATIO: f32 = 3.;
/// A button's press fill arrives almost at once and is given back over a fifth of a second,
/// which is what makes a press read as a press rather than a blink.
const PRESS_IN: Duration = Duration::from_millis(45);
const PRESS_OUT: Duration = Duration::from_millis(210);
/// Most menus disappear immediately. Only the overflow menu slides back up.
const POPUP_IN: Duration = Duration::from_millis(250);
pub(super) const POPUP_OUT: Duration = Duration::from_millis(160);

/// Where a control keeps its hover fill: whether the pointer is on it.
#[derive(Default)]
struct Hovers {
    /// Something that follows the pointer has it, and nothing under it lights up.
    taken: bool,
    rows: HashSet<u64>,
    wheel: Option<(gpui::AnyWindowHandle, gpui::Point<Pixels>)>,
}

impl Global for Hovers {}

/// Which buttons are held down. A press outlives the frame it began in, and its fill fades
/// out after the pointer lets go.
#[derive(Default)]
struct Presses {
    rows: HashSet<u64>,
}

impl Global for Presses {}

/// The key one hoverable control keeps its fill under, from the list it lives in and its
/// place in that list.
pub(super) fn key(list: &str, index: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    list.hash(&mut hasher);
    index.hash(&mut hasher);
    hasher.finish()
}

/// Whether the pointer is on the control.
pub(super) fn state(cx: &App, key: u64) -> bool {
    cx.try_global::<Hovers>()
        .is_some_and(|hovers| !hovers.taken && hovers.rows.contains(&key))
}

/// A rubber band has the pointer from its first move until it is let go.
pub(crate) fn take_pointer(cx: &mut App, taken: bool) {
    cx.default_global::<Hovers>().taken = taken;
}

// Do not retain every entry ever scrolled past. A disappearing row (a menu
// closing or the list being replaced) can skip its final mouse-leave event.
fn update_active(rows: &mut HashSet<u64>, key: u64, on: bool) -> bool {
    if !on {
        return rows.remove(&key);
    }
    if rows.len() >= 32 {
        rows.clear();
    }
    rows.insert(key)
}

fn set(cx: &mut App, key: u64, on: bool) -> bool {
    update_active(&mut cx.default_global::<Hovers>().rows, key, on)
}

// The wheel moves the rows, even when the pointer hasn't moved. GPUI
// resolves the hit again after the gesture. That change in which row is
// hot must not start two new springs for each notch of a stationary wheel.
pub(crate) fn scroll_at(position: gpui::Point<Pixels>, window: &Window, cx: &mut App) {
    cx.default_global::<Hovers>().wheel = Some((window.window_handle(), position));
}

pub(crate) fn pointer_moved(position: gpui::Point<Pixels>, window: &Window, cx: &mut App) {
    if let Some(previous) = cx.try_global::<Hovers>().and_then(|h| h.wheel)
        && previous != (window.window_handle(), position)
    {
        cx.global_mut::<Hovers>().wheel = None;
    }
}

pub(crate) fn row_hover(
    row: Stateful<Div>,
    key: u64,
    hovered: bool,
    fill: u32,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let stationary = cx.try_global::<Hovers>().and_then(|h| h.wheel)
        == Some((window.window_handle(), window.mouse_position()));
    if stationary {
        // Hover listeners pause while a wheel gesture is moving the content.
        // A stored row identity would carry its fill up the screen. Let the
        // current hitbox draw it when the pointer has a stable target again.
        return hold(row.hover(move |style| style.bg(gpui::rgb(fill))), key);
    }
    fade(row, key, hovered, fill)
}

/// The pointer entering or leaving a control: the fill follows it, and the control repaints
/// while it does.
pub(super) fn tracker<E: Render + 'static>(
    key: u64,
    entity: WeakEntity<E>,
) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    move |hovered: &bool, _: &mut Window, cx: &mut App| {
        if set(cx, key, *hovered) {
            let _ = entity.update(cx, |_, cx| cx.notify());
        }
    }
}

/// Whether the button is held down.
/// Says that a control is held, or no longer is. Answers whether that is news.
pub(crate) fn set_pressed(cx: &mut App, key: u64, held: bool) -> bool {
    let presses = &mut cx.default_global::<Presses>().rows;
    if held {
        // There is only one left mouse button. A second press also retires
        // an orphan left by a window or tab that closed before release.
        presses.clear();
    }
    update_active(presses, key, held)
}

pub(super) fn is_pressed(cx: &App, key: u64) -> bool {
    cx.try_global::<Presses>()
        .is_some_and(|presses| presses.rows.contains(&key))
}

/// How a flat control looks: at rest, under the pointer, or held with the pointer still on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    Rest,
    Over,
    Held,
}

pub(crate) fn look(cx: &App, key: u64) -> Look {
    match (state(cx, key), is_pressed(cx, key)) {
        (true, true) => Look::Held,
        (true, false) => Look::Over,
        (false, _) => Look::Rest,
    }
}

/// How long WinUI's command buttons take from one look to the next.
const SUBTLE: Duration = Duration::from_millis(83);

/// The fill of a flat control. Only the commands of a bar fade from one to the next. The others
/// change at once.
pub(crate) fn subtle(
    row: Stateful<Div>,
    key: u64,
    look: Look,
    theme: crate::fluent::Theme,
    fades: bool,
) -> AnyElement {
    let (over, held) = (theme.subtle(false), theme.subtle(true));
    // Both are the same ink, thinner while held, so that one number runs through all three.
    let thin = if over.a > 0. { held.a / over.a } else { 1. };
    let (fill, target) = match look {
        Look::Rest => (over, 0.),
        Look::Over => (over, 1.),
        Look::Held if theme.contrast() => (held, 1.),
        Look::Held => (over, thin),
    };
    let playback = if fades {
        SpringPlayback::Running
    } else {
        SpringPlayback::Completed
    };
    let spring = SpringAnimation::new(fill_spring(SUBTLE))
        .to(target)
        .playback(playback);
    row.with_spring(
        ElementId::NamedInteger("hover".into(), key),
        spring,
        move |row, phase: f32| {
            let strength = phase.clamp(0., 1.);
            if strength < 0.002 {
                row
            } else {
                row.bg(gpui::Rgba {
                    a: fill.a * strength,
                    ..fill
                })
            }
        },
    )
    .into_any_element()
}

/// A control whose fill changes between its looks over WinUI's `BrushTransition`. `paint` is given
/// where it is on the way: 0 at rest, 1 under the pointer and 2 held.
pub(crate) fn between_looks(
    control: Stateful<Div>,
    key: u64,
    look: Look,
    paint: impl FnOnce(Stateful<Div>, f32) -> Stateful<Div> + 'static,
) -> AnyElement {
    let target = match look {
        Look::Rest => 0.,
        Look::Over => 1.,
        Look::Held => 2.,
    };
    control
        .with_spring(
            ElementId::NamedInteger("look".into(), key),
            SpringAnimation::new(fill_spring(SUBTLE)).to(target),
            paint,
        )
        .into_any_element()
}

/// The colour at `at` on the way through the three of `looks`.
pub(crate) fn mix(looks: [gpui::Rgba; 3], at: f32) -> gpui::Rgba {
    let at = at.clamp(0., 2.);
    let (from, to, t) = if at < 1. {
        (looks[0], looks[1], at)
    } else {
        (looks[1], looks[2], at - 1.)
    };
    let step = |a: f32, b: f32| a + (b - a) * t;
    gpui::Rgba {
        r: step(from.r, to.r),
        g: step(from.g, to.g),
        b: step(from.b, to.b),
        a: step(from.a, to.a),
    }
}

/// Pair a press with its release even after the pointer leaves the button.
/// A release outside removes the ink without firing a click.
pub(super) fn track_press<E: Render + 'static>(
    row: Stateful<Div>,
    key: u64,
    cx: &Context<E>,
) -> Stateful<Div> {
    let change = |held| {
        cx.listener(move |_: &mut E, _: &gpui::MouseUpEvent, _, cx| {
            if set_pressed(cx, key, held) {
                cx.notify();
            }
        })
    };
    row.on_mouse_down(
        MouseButton::Left,
        cx.listener(move |_, _, _, cx| {
            set_pressed(cx, key, true);
            cx.notify();
        }),
    )
    .on_mouse_up(MouseButton::Left, change(false))
    .on_mouse_up_out(MouseButton::Left, change(false))
}

/// The fill a button takes while it is held, laid over the hover fill it may have, and given
/// back over a spring once the pointer lets go.
pub(super) fn press_fill(key: u64, held: bool, colour: u32, radius: f32) -> AnyElement {
    let spring =
        SpringAnimation::new(fill_spring(if held { PRESS_IN } else { PRESS_OUT })).to(held);
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .rounded(px(radius))
        .with_spring(
            ElementId::NamedInteger("press".into(), key),
            spring,
            move |layer, phase| match alpha(phase.0) {
                0 => layer,
                value => layer.bg(rgba((colour << 8) | value)),
            },
        )
        .into_any_element()
}

/// A fill's strength, from nothing to whole, as the alpha byte of its colour.
pub(super) fn alpha(value: f32) -> u32 {
    (value.clamp(0., 1.) * 255.) as u32
}

/// A control with the hover fill it is owed, faded in or out.
///
/// The fill rides a spring under one id for the control's whole life, so the control keeps
/// its identity, and with it a press waiting for its release, while the fill turns round.
/// Restarting a timed animation under a fresh id instead remounts the control: the press is
/// lost, and the hover listener left behind on the old element reports the pointer gone,
/// which starts the fade over again on the next frame, and the one after.
pub(super) fn fade(row: Stateful<Div>, key: u64, hovered: bool, fill: u32) -> AnyElement {
    hover_fill(row, key, hovered, fill, SpringPlayback::Running)
}

fn hover_fill(
    row: Stateful<Div>,
    key: u64,
    hovered: bool,
    fill: u32,
    playback: SpringPlayback,
) -> AnyElement {
    let spring = SpringAnimation::new(fill_spring(if hovered { HOVER_IN } else { HOVER_OUT }))
        .to(hovered)
        .playback(playback);
    row.with_spring(
        ElementId::NamedInteger("hover".into(), key),
        spring,
        move |row, phase| match alpha(phase.0) {
            // A control at rest keeps the fill of its own it may have.
            0 => row,
            value => row.bg(rgba((fill << 8) | value)),
        },
    )
    .into_any_element()
}

/// A control in force, such as the selected row: it keeps its own fill, and a hover fill it had
/// goes at once. It sits under the same id as its fade, so becoming the one in force does not
/// remount it and a press on it still reaches its release.
pub(super) fn hold(row: Stateful<Div>, key: u64) -> AnyElement {
    let spring = SpringAnimation::new(fill_spring(HOVER_OUT))
        .to(false)
        .playback(SpringPlayback::Completed);
    row.with_spring(
        ElementId::NamedInteger("hover".into(), key),
        spring,
        |row, _| row,
    )
    .into_any_element()
}

/// An overdamped spring that settles to a thousandth of its travel in `duration`. Its slow
/// mode decays at ω / (ζ + √(ζ² − 1)), and a thousandth is left after ln 1000 of its time
/// constants.
fn fill_spring(duration: Duration) -> SpringConfig {
    let ratio = HOVER_DAMPING_RATIO;
    let time_constant = duration.as_secs_f32() / 1000f32.ln();
    let natural = (ratio + (ratio * ratio - 1.).sqrt()) / time_constant;
    SpringConfig::new(natural * natural, 2. * ratio * natural, 1.)
}

/// Keep the final layout stable. Offset during prepaint so hit tests move with the rows.
struct Reveal {
    child: AnyElement,
    hidden: f32,
}

impl Element for Reveal {
    type RequestLayoutState = ();
    type PrepaintState = Option<ContentMask<Pixels>>;

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        // Clip only above the anchor. Shadows and submenus extend past the other edges.
        let mask = (self.hidden > 0.).then(|| {
            let mut mask = window.content_mask();
            let top = bounds
                .top()
                .max(mask.bounds.top())
                .min(mask.bounds.bottom());
            mask.bounds.size.height = mask.bounds.bottom() - top;
            mask.bounds.origin.y = top;
            mask
        });
        let offset = point(px(0.), -bounds.size.height * self.hidden);
        window.with_content_mask(mask, |window| {
            window.with_element_offset(offset, |window| {
                self.child.prepaint(window, cx);
            });
        });
        mask
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        mask: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(*mask, |window| self.child.paint(window, cx));
    }
}

/// WinUI's Expander brings its rows down from behind the header and takes them back in half the
/// time.
const UNROLL: Duration = Duration::from_millis(333);
const ROLL_UP: Duration = Duration::from_millis(167);

/// How much of an expander's rows is still behind the header, or none once they have arrived. The
/// curves are WinUI's KeySplines "0,0,0,1" and "1,1,0,1", which can be solved for the time.
pub(crate) fn unrolled(elapsed: Duration, opening: bool) -> Option<f32> {
    let time = elapsed.as_secs_f32() / if opening { UNROLL } else { ROLL_UP }.as_secs_f32();
    if time >= 1. {
        return None;
    }
    Some(if opening {
        let t = time.cbrt();
        1. - t * t * (3. - 2. * t)
    } else {
        let t = (1. + (2. * time - 1.).cbrt()) / 2.;
        1. - (1. - t).powi(3)
    })
}

/// The rows of an expander on their way. They have their whole room from the start, and what is
/// still behind the header is neither seen nor pressed.
pub(crate) fn unroll(rows: impl IntoElement, hidden: f32) -> AnyElement {
    Reveal {
        child: rows.into_any_element(),
        hidden,
    }
    .into_any_element()
}

/// Normalized travel across the command bar and cascading menus. The
/// overflow panel starts farther up and uses a separate curve for closing.
fn hidden(t: f32, closing: bool, roomy: bool) -> f32 {
    let remaining = 1. - t.clamp(0., 1.);
    if closing {
        1. - remaining.powf(2.35)
    } else {
        (if roomy { 0.8 } else { 0.5 }) * remaining.powf(1.7) / (1. + 3.3 * t)
    }
}

pub(super) fn popup(panel: Stateful<Div>, id: ElementId, closing: bool) -> AnyElement {
    menu_popup(panel, id, closing, false)
}

pub(super) fn menu_popup(
    panel: Stateful<Div>,
    id: ElementId,
    closing: bool,
    roomy: bool,
) -> AnyElement {
    let duration = if closing { POPUP_OUT } else { POPUP_IN };
    Reveal {
        child: panel.into_any_element(),
        hidden: 0.,
    }
    .with_animation(id, Animation::new(duration), move |mut panel, t| {
        panel.hidden = hidden(t, closing, roomy);
        panel
    })
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_arrive_from_behind_the_header_and_go_back() {
        let at = |ms, opening| unrolled(Duration::from_millis(ms), opening);
        // Points of the splines worked out forwards: x = t³ with y = 3t² - 2t³ at t = ½, and
        // x = 3t - 6t² + 4t³ with y = 1 - (1 - t)³ at t = ½ and t = ¼.
        for (time, opening, y) in [
            (0.125, true, 0.5),
            (0.5, false, 0.875),
            (0.4375, false, 0.578125),
        ] {
            let whole = if opening { UNROLL } else { ROLL_UP };
            let hidden = unrolled(whole.mul_f32(time), opening).unwrap();
            let travelled = if opening { 1. - hidden } else { hidden };
            assert!((travelled - y).abs() < 0.001, "{travelled}, not {y}");
        }
        assert_eq!(at(0, true), Some(1.));
        assert_eq!(at(0, false), Some(0.));
        assert_eq!((at(333, true), at(167, false)), (None, None));
        for opening in [true, false] {
            let way: Vec<_> = (0..167).filter_map(|ms| at(ms, opening)).collect();
            assert!(way.is_sorted_by(|a, b| if opening { a >= b } else { a <= b }));
        }
    }

    #[test]
    fn a_fill_passes_through_each_look() {
        let grey = |v: f32| gpui::Rgba {
            r: v,
            g: v,
            b: v,
            a: 1.,
        };
        let looks = [grey(0.), grey(0.5), grey(0.25)];
        for (at, expected) in [(0., 0.), (0.5, 0.25), (1., 0.5), (1.5, 0.375), (2.4, 0.25)] {
            assert_eq!(mix(looks, at).r, expected, "at {at}");
        }
    }

    #[test]
    fn opening_travel_matches_the_menu_bursts() {
        // Compare the times between visible positions. This cancels out
        // first-frame delay and allows menus of different heights to agree.
        for (roomy, intervals) in [
            (false, [32, 59, 96, 119, 158, 181]),
            (true, [27, 50, 88, 107, 136, 158]),
        ] {
            let duration = POPUP_IN.as_millis() as i32;
            let cross = |level| {
                (0..=duration)
                    .find(|ms| hidden(*ms as f32 / duration as f32, false, roomy) <= level)
                    .unwrap()
            };
            let base = cross(0.25);
            for (level, expected) in [0.15, 0.10, 0.05, 0.03, 0.01, 0.004]
                .into_iter()
                .zip(intervals)
            {
                let elapsed = cross(level) - base;
                assert!(
                    (elapsed - expected).abs() <= 7,
                    "At {level}, {elapsed} ms vs {expected} ms"
                );
            }
        }
    }

    #[test]
    fn popup_offsets_follow_the_measured_envelopes() {
        for (ms, offset) in [
            (0., 236.),
            (24., 133.),
            (61., 83.),
            (97., 48.),
            (133., 23.),
            (180., 7.),
            (240., 0.),
        ] {
            let value = hidden(ms / (POPUP_IN.as_secs_f32() * 1000.), false, false) * 466.;
            assert!(
                (value - offset).abs() < 18.,
                "At {ms} ms, {value} vs {offset}"
            );
        }
        for (ms, offset) in [
            (32., 200.),
            (56., 340.),
            (68., 400.),
            (91., 455.),
            (117., 490.),
            (160., 520.),
        ] {
            let value = hidden(ms / 160., true, true) * 520.;
            assert!(
                (value - offset).abs() < 25.,
                "At {ms} ms, {value} vs {offset}"
            );
        }
        assert_eq!(hidden(0., false, true), 0.8);
        assert_eq!(hidden(1., false, true), 0.);
    }
}
