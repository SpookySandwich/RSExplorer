//! One scroll rail for normal and virtualized containers. Measure after the target's
//! prepaint so dragging, wheel movement and resizing all use this frame's geometry.
use std::{
    cell::Cell,
    panic::Location,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    Along, AnyElement, Axis, BorderStyle, Bounds, DispatchPhase, ElementId, HitboxBehavior,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollHandle, Styled, Window, canvas, fill, point, px, quad, rgb, size,
};

pub(crate) use crate::theme_glyph::scroll::BAND;
use crate::{
    fluent::Theme,
    theme_glyph::{Interaction as Ink, scroll::Part},
};

const REST: f32 = 2.5;
const EXPANDED: f32 = 6.5;
const LINE: f32 = 28.;
const EXPAND: Duration = Duration::from_millis(110);
const INDICATOR_TIME: Duration = Duration::from_millis(500);
const INDICATOR_BAND: f32 = 8.;
const INDICATOR_WIDTH: f32 = 2.;
const REPEAT_DELAY: Duration = Duration::from_millis(370);
const REPEAT: Duration = Duration::from_millis(52);

#[derive(Clone)]
enum Model {
    Pixels(Option<f32>),
    Columns,
    Indicator {
        content: Option<f32>,
        keyboard: Option<Instant>,
    },
    Rows(Rows, Rc<dyn Fn(usize, isize) -> usize>),
    Items(Rc<dyn Counted>),
}

/// A list whose scroll bar shows something else than how many points of it are in view, such as
/// how many lines. `page` is what is in view, `from` where that starts and `reach` where it starts
/// at the end of the list.
pub(crate) trait Counted {
    /// Where one click on an arrow leads.
    fn step(&self, from: f32, forward: bool) -> f32;
    /// Where a click beside the grip leads.
    fn turn(&self, page: f32, from: f32, reach: f32, forward: bool) -> f32;
    /// The share of the list that is in view, and how far along it is, from 0 to 1.
    fn measure(&self, page: f32, from: f32, reach: f32) -> (f32, f32);
    /// Where the list starts when it is this far along.
    fn place(&self, page: f32, reach: f32, along: f32) -> f32;
}

/// A scrollbar with discrete positions, including a leading inset visible
/// only at the beginning. Its thumb reflects the number of rows on screen.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rows {
    pub leading: f32,
    pub stride: f32,
    pub count: usize,
    pub page: usize,
}

impl Rows {
    pub(crate) fn last(self) -> usize {
        self.count.saturating_sub(self.page)
    }
    pub(crate) fn jump(self) -> usize {
        self.page.saturating_sub(1).max(1)
    }

    pub(crate) fn offset(self, first: usize) -> f32 {
        let first = first.min(self.last());
        if first == 0 {
            0.
        } else {
            self.leading + first as f32 * self.stride
        }
    }
    pub(crate) fn first(self, offset: f32) -> usize {
        (((offset - self.leading) / self.stride).round().max(0.) as usize).min(self.last())
    }
}

impl Model {
    fn next(&self, from: f32, step: Step, page: f32, reach: f32) -> f32 {
        let direction = if step.forward { 1. } else { -1. };
        match self {
            Self::Rows(range, advance) => {
                let by = if step.page { range.jump() } else { 1 };
                range.offset(advance(range.first(from), by as isize * direction as isize))
            }
            Self::Columns => {
                const LINE: f32 = 5.;
                let by = if step.page {
                    (page - LINE).max(LINE)
                } else {
                    LINE
                };
                from + direction * by
            }
            Self::Items(list) if step.page => list.turn(page, from, reach, step.forward),
            _ if step.page => from + direction * page,
            Self::Items(list) => list.step(from, step.forward),
            Self::Pixels(_) | Self::Indicator { .. } => from + direction * LINE,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Step {
    forward: bool,
    page: bool,
}

#[track_caller]
pub(crate) fn thumb(handle: &ScrollHandle) -> Option<AnyElement> {
    Some(rail(handle, Axis::Vertical, Model::Pixels(None)))
}

#[track_caller]
pub(crate) fn thumb_of(handle: &ScrollHandle, content: f64) -> Option<AnyElement> {
    Some(rail(
        handle,
        Axis::Vertical,
        Model::Pixels(Some(content as f32)),
    ))
}

#[track_caller]
pub(crate) fn menu(handle: &ScrollHandle, content: f32, keyboard: Option<Instant>) -> AnyElement {
    rail(
        handle,
        Axis::Vertical,
        Model::Indicator {
            content: Some(content),
            keyboard,
        },
    )
}

/// XAML surfaces draw the thin transient overlay along the outer edge.
/// The measured scroll range includes virtual children. A zero range
/// creates neither a hit target nor a timer.
#[track_caller]
pub(crate) fn indicator(handle: &ScrollHandle, keyboard: Option<Instant>) -> AnyElement {
    rail(
        handle,
        Axis::Vertical,
        Model::Indicator {
            content: None,
            keyboard,
        },
    )
}

#[track_caller]
pub(crate) fn rows(
    handle: &ScrollHandle,
    range: Rows,
    advance: impl Fn(usize, isize) -> usize + 'static,
) -> AnyElement {
    rail(handle, Axis::Vertical, Model::Rows(range, Rc::new(advance)))
}

/// Include the fixed header above the scrolling rows in the track. Page
/// distance and the scroll limit still come entirely from the row viewport.
#[track_caller]
pub(crate) fn items(handle: &ScrollHandle, axis: Axis, list: Rc<dyn Counted>) -> AnyElement {
    rail(handle, axis, Model::Items(list))
}

/// A table pages with one horizontal line of overlap.
#[track_caller]
pub(crate) fn columns(handle: &ScrollHandle) -> AnyElement {
    rail(handle, Axis::Horizontal, Model::Columns)
}

#[derive(Clone, Copy, Debug)]
struct Track {
    extent: f32,
    page: f32,
    reach: f32,
    pad: f32,
    start: f32,
    length: f32,
    travel: f32,
    units: Option<Rows>,
}

impl Track {
    fn measure(
        extent: f32,
        page: f32,
        reach: f32,
        offset: f32,
        model: &Model,
        scale: f32,
    ) -> Option<Self> {
        // A column scrollbar has a fixed physical length at any offset.
        // Round its length before distributing travel, as the native control
        // does, instead of separately rounding both ends as the grip moves.
        let columns = matches!(model, Model::Columns);
        let whole = columns || matches!(model, Model::Items(_));
        let snap = |points: f32| {
            if whole {
                (points * scale).round() / scale
            } else {
                points
            }
        };
        let resolution = if columns { 0.5 / scale } else { 0.5 };
        if extent < 4. || page <= 0. || reach < resolution {
            return None;
        }
        // Indicators have no line buttons. A page has a one-point outer inset.
        let pad = match model {
            Model::Indicator {
                content: Some(_), ..
            } => 0.,
            Model::Indicator { content: None, .. } => 1.,
            _ => snap(BAND.min(extent * 0.18)),
        };
        let track = extent - 2. * pad;
        let mut along = offset / reach;
        let mut units = None;
        let proportion = match model {
            Model::Rows(rows, _) => {
                if rows.last() == 0 {
                    return None;
                }
                units = Some(*rows);
                along = rows.first(offset) as f32 / rows.last() as f32;
                rows.page as f32 / rows.count as f32
            }
            Model::Items(list) => {
                let share;
                (share, along) = list.measure(page, offset, reach);
                share
            }
            Model::Columns | Model::Pixels(_) | Model::Indicator { .. } => page / (page + reach),
        };
        let min_travel = if columns { 1. / scale } else { 0.25 };
        let length = snap((track * proportion).max(BAND.min(track * 0.65))).min(track - min_travel);
        let travel = track - length;
        let start = snap(pad + travel * along.clamp(0., 1.));
        Some(Self {
            extent,
            page,
            reach,
            pad,
            start,
            length,
            travel,
            units,
        })
    }
    #[cfg(test)]
    fn new(extent: f32, content: f32, offset: f32) -> Option<Self> {
        Self::measure(
            extent,
            extent,
            content - extent,
            offset,
            &Model::Pixels(None),
            1.,
        )
    }

    /// How far along a grip held `grab` below its top is.
    fn along(self, pointer: f32, grab: f32) -> f32 {
        ((pointer - self.pad - grab) / self.travel).clamp(0., 1.)
    }

    fn offset(self, pointer: f32, grab: f32) -> f32 {
        let t = self.along(pointer, grab);
        if let Some(rows) = self.units {
            return rows.offset((t * rows.last() as f32).round() as usize);
        }
        t * self.reach
    }

    /// Holding beside the thumb repeats a page until the thumb reaches the
    /// pointer. Holding an arrow repeats individual lines instead.
    fn step(self, pointer: f32) -> Option<Step> {
        if pointer < self.pad {
            return Some(Step {
                forward: false,
                page: false,
            });
        }
        if pointer >= self.extent - self.pad {
            return Some(Step {
                forward: true,
                page: false,
            });
        }
        if pointer < self.start {
            return Some(Step {
                forward: false,
                page: true,
            });
        }
        if pointer >= self.start + self.length {
            return Some(Step {
                forward: true,
                page: true,
            });
        }
        None
    }
}

#[derive(Clone, Copy)]
enum Press {
    Drag(f32),
    Step { step: Step, next: Instant },
}

#[derive(Default)]
struct Interaction {
    press: Cell<Option<Press>>,
    hover: Cell<bool>,
    over: Cell<Option<Step>>,
    expanded: Cell<f32>,
    last: Cell<Option<Instant>>,
    offset: Cell<Option<Pixels>>,
    hide_at: Cell<Option<Instant>>,
}

impl Interaction {
    /// Coalesce key repeats and wheel input into one pending wake-up.
    /// An idle or dismissed menu should never need a frame timer.
    fn indicator(
        self: &Rc<Self>,
        offset: Pixels,
        keyboard: Option<Instant>,
        hold: Duration,
        window: &mut Window,
        cx: &mut gpui::App,
    ) -> bool {
        let moved = self
            .offset
            .replace(Some(offset))
            .is_some_and(|old| old != offset);
        let now = Instant::now();
        let activity = if moved { Some(now) } else { keyboard };
        let pending = self.hide_at.get();
        let until = activity.map(|at| at + hold).max(pending);
        let Some(until) = until.filter(|end| *end > now) else {
            return false;
        };
        self.hide_at.set(Some(until));
        if pending.is_none() {
            let state = Rc::downgrade(self);
            window
                .spawn(cx, async move |cx| {
                    let mut deadline = until;
                    loop {
                        cx.background_executor()
                            .timer(deadline.saturating_duration_since(Instant::now()))
                            .await;
                        let Some(state) = state.upgrade() else { return };
                        let Some(end) = state.hide_at.get() else {
                            return;
                        };
                        if end <= Instant::now() {
                            state.hide_at.set(None);
                            let _ = cx.update(|window, _| window.refresh());
                            return;
                        }
                        deadline = end;
                    }
                })
                .detach();
        }
        true
    }

    fn advance(current: f32, target: f32, elapsed: Duration) -> f32 {
        // Limit the change from the current value. Clamping the current
        // value around the destination can leave a fractional remainder
        // forever on a monitor with a steady refresh interval.
        let step = elapsed.as_secs_f32() / EXPAND.as_secs_f32();
        target.clamp(current - step, current + step)
    }

    fn animate(&self, window: &Window, cx: &gpui::App) -> f32 {
        let always = Theme::always_show_scrollbars(cx);
        let target = if always || self.hover.get() || self.press.get().is_some() {
            1.
        } else {
            0.
        };
        if always || cx.reduce_motion() {
            self.expanded.set(target);
            self.last.set(None);
            return target;
        }
        let now = Instant::now();
        let dt = self
            .last
            .replace(Some(now))
            .map_or(Duration::ZERO, |last| now.saturating_duration_since(last));
        let progress = Self::advance(self.expanded.get(), target, dt);
        self.expanded.set(progress);
        if progress != target {
            window.request_animation_frame();
        }
        progress
    }
}

fn strip(axis: Axis, origin: Point<Pixels>, start: f32, length: f32, width: f32) -> Bounds<Pixels> {
    let inset = (BAND - width) * 0.5;
    match axis {
        Axis::Vertical => Bounds::new(
            origin + point(px(inset), px(start)),
            size(px(width), px(length)),
        ),
        Axis::Horizontal => Bounds::new(
            origin + point(px(start), px(inset)),
            size(px(length), px(width)),
        ),
    }
}

fn scroll(handle: &ScrollHandle, axis: Axis, value: f32, reach: f32, window: &mut Window) {
    let current = handle.offset();
    let next = current.apply_along(axis, |_| px(-value.clamp(0., reach)));
    if next != current {
        handle.set_offset(next);
        window.refresh();
    }
}

#[track_caller]
fn rail(handle: &ScrollHandle, axis: Axis, model: Model) -> AnyElement {
    let measure_model = model.clone();
    let id = ElementId::CodeLocation(*Location::caller());
    let measured = handle.clone();
    let handle = handle.clone();
    canvas(
        move |bounds, window, cx| {
            let target = measured.bounds();
            let page = f32::from(target.size.along(axis));
            let mut start = target.origin.along(axis);
            if axis == Axis::Vertical
                && matches!(measure_model, Model::Items(..))
                && start > bounds.top()
            {
                start = bounds.top();
            }
            let extent = page + f32::from(target.origin.along(axis) - start);
            let reach = match measure_model {
                Model::Pixels(Some(content))
                | Model::Indicator {
                    content: Some(content),
                    ..
                } => content - page,
                _ => f32::from(measured.max_offset().along(axis)),
            };
            let track = Track::measure(
                extent,
                page,
                reach,
                -f32::from(measured.offset().along(axis)),
                &measure_model,
                window.scale_factor(),
            )?;
            let origin = match axis {
                Axis::Vertical => point(bounds.right() - px(BAND), start),
                Axis::Horizontal => point(start, bounds.bottom() - px(BAND)),
            };
            let state = window.use_keyed_state(id, cx, |_, _| Rc::new(Interaction::default()));
            let state = state.read(cx).clone();
            let mut hit = strip(axis, origin, 0., extent, BAND);
            if matches!(measure_model, Model::Indicator { .. })
                && !Theme::always_show_scrollbars(cx)
                && state.expanded.get() == 0.
            {
                hit.origin.x += px(BAND - INDICATOR_BAND);
                hit.size.width = px(INDICATOR_BAND);
            }
            let hitbox = window.insert_hitbox(hit, HitboxBehavior::BlockMouseExceptScroll);
            Some((track, origin, hitbox, state))
        },
        move |_, frame, window, cx| {
            let Some((track, origin, hitbox, state)) = frame else {
                return;
            };
            let local = move |at: Point<Pixels>| f32::from((at - origin).along(axis));
            let progress = state.animate(window, cx);
            let theme = Theme::for_window(window);
            let indicator = matches!(&model, Model::Indicator { .. });
            let rest = if indicator { INDICATOR_WIDTH } else { REST };
            let width = rest + progress * (EXPANDED - rest);
            let visible = match &model {
                Model::Indicator { keyboard, content } => {
                    let hold = if content.is_some() {
                        INDICATOR_TIME
                    } else {
                        Duration::from_millis(590)
                    };
                    progress > 0. || state.indicator(handle.offset().y, *keyboard, hold, window, cx)
                }
                _ => true,
            };
            let pointer = local(window.mouse_position());
            let hovered = state.hover.get();
            let active = state.press.get();
            // Native themed scroll bars own the full band, including the
            // stationary part beside a fixed header.
            let overlay = indicator || axis == Axis::Vertical && matches!(&model, Model::Pixels(_));
            if !overlay || progress > 0. {
                let band = strip(axis, origin, 0., track.extent, BAND);
                window.paint_quad(fill(band, rgb(theme.rail_band)));
                // One pixel along the list, as in Windows' own picture of the track.
                let hairline = band
                    .size
                    .apply_along(axis.invert(), |_| px(1. / window.scale_factor()));
                window.paint_quad(fill(
                    Bounds::new(band.origin, hairline),
                    rgb(theme.rail_lining()),
                ));
            }
            if progress > 0. && track.pad > 10. {
                for forward in [false, true] {
                    let step = Step {
                        forward,
                        page: false,
                    };
                    let ink = if !hovered || track.step(pointer) != Some(step) {
                        Ink::Rest
                    } else if matches!(active,Some(Press::Step{step:s,..}) if s==step) {
                        Ink::Pressed
                    } else {
                        Ink::Hot
                    };
                    let start = if forward {
                        track.extent - track.pad
                    } else {
                        0.
                    };
                    let arrow = Part::Arrow {
                        axis,
                        forward,
                        state: ink,
                    };
                    if !arrow.paint(strip(axis, origin, start, track.pad, BAND), window, cx) {
                        let sign = if forward { -1. } else { 1. };
                        for i in 0..4 {
                            let at = start + track.pad / 2. + (i as f32 - 2.) * sign;
                            window.paint_quad(fill(
                                strip(axis, origin, at, 1., 1. + 2. * i as f32),
                                rgb(theme.scroll_thumb),
                            ));
                        }
                    }
                }
            }
            let thumb = Part::Thumb {
                axis,
                expanded: progress >= 1.,
            };
            let bounds = strip(axis, origin, track.start, track.length, BAND);
            if theme.contrast() && visible && !overlay {
                // Windows' contrast style has a box as wide as the bar, in the button's colours.
                window.paint_quad(quad(
                    bounds,
                    px(0.),
                    rgb(theme.button_face),
                    px(1. / window.scale_factor()),
                    rgb(theme.button_ink),
                    BorderStyle::Solid,
                ));
            } else if visible
                && (overlay && progress == 0.
                    || progress > 0. && progress < 1.
                    || !thumb.paint(bounds, window, cx))
            {
                let mut grip = strip(axis, origin, track.start, track.length, width);
                if indicator {
                    grip.origin.x += px((BAND - INDICATOR_BAND) * 0.5 * (1. - progress));
                }
                window
                    .paint_quad(fill(grip, rgb(theme.scroll_thumb)).corner_radii(px(width * 0.5)));
            }

            if let Some(Press::Step { step, next }) = active {
                let now = Instant::now();
                if now >= next {
                    if track.step(pointer) == Some(step) && hovered {
                        let repeated = handle.clone();
                        let advance = model.clone();
                        window.on_next_frame(move |window, _| {
                            let current = -f32::from(repeated.offset().along(axis));
                            scroll(
                                &repeated,
                                axis,
                                advance.next(current, step, track.page, track.reach),
                                track.reach,
                                window,
                            );
                        });
                    }
                    state.press.set(Some(Press::Step {
                        step,
                        next: now + REPEAT,
                    }));
                }
                window.request_animation_frame();
            }
            let counted = if let Model::Items(list) = &model {
                Some(list.clone())
            } else {
                None
            };
            let down = state.clone();
            let pressed = handle.clone();
            let over = hitbox.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture
                    || event.button != MouseButton::Left
                    || !over.is_hovered_at(event.position, window)
                {
                    return;
                }
                cx.stop_propagation();
                let pointer = local(event.position);
                let press = if let Some(step) = track.step(pointer) {
                    let current = -f32::from(pressed.offset().along(axis));
                    scroll(
                        &pressed,
                        axis,
                        model.next(current, step, track.page, track.reach),
                        track.reach,
                        window,
                    );
                    Press::Step {
                        step,
                        next: Instant::now() + REPEAT_DELAY,
                    }
                } else {
                    Press::Drag(((pointer - track.start) / track.length).clamp(0., 1.))
                };
                down.hover.set(true);
                down.press.set(Some(press));
                window.refresh();
            });
            let moved = state.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let hovered = hitbox.is_hovered_at(event.position, window);
                let over = if hovered {
                    track.step(local(event.position))
                } else {
                    None
                };
                if moved.over.replace(over) != over {
                    window.refresh();
                }
                if moved.hover.replace(hovered) != hovered {
                    moved.last.set(Some(Instant::now()));
                    window.refresh();
                }
                let Some(press) = moved.press.get() else {
                    return;
                };
                if event.pressed_button != Some(MouseButton::Left) {
                    moved.press.set(None);
                    window.refresh();
                    return;
                }
                cx.stop_propagation();
                if let Press::Drag(grab) = press {
                    let (pointer, grab) = (local(event.position), grab * track.length);
                    let offset = counted.as_ref().map_or_else(
                        || track.offset(pointer, grab),
                        |list| list.place(track.page, track.reach, track.along(pointer, grab)),
                    );
                    scroll(&handle, axis, offset, track.reach, window);
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && event.button == MouseButton::Left
                    && state.press.take().is_some()
                {
                    cx.stop_propagation();
                    window.refresh();
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolling_columns_preserves_the_physical_thumb_length() {
        for (offset, start) in [
            (0., 34.),
            (10., 38.),
            (364., 164.),
            (612., 253.),
            (634., 261.),
            (814., 326.),
            (834., 333.),
        ] {
            let track = Track::measure(286., 286., 417., offset / 2., &Model::Columns, 2.).unwrap();
            assert_eq!((track.start * 2., track.length * 2.), (start, 205.));
            assert_eq!(track.offset(track.extent - track.pad, track.length), 417.);
        }
    }

    #[test]
    fn column_line_and_page_both_keep_an_overlap() {
        let step = Step {
            forward: true,
            page: false,
        };
        assert_eq!(Model::Columns.next(0., step, 286., 417.), 5.);
        assert_eq!(
            Model::Columns.next(0., Step { page: true, ..step }, 286., 417.),
            281.
        );
        assert_eq!(
            Model::Columns.next(
                286.,
                Step {
                    forward: false,
                    page: true
                },
                286.,
                417.
            ),
            5.
        );
    }

    #[test]
    fn menu_indicator_reaches_the_ends_without_line_button_gutters() {
        let model = Model::Indicator {
            content: Some(1120.),
            keyboard: None,
        };
        let first = Track::measure(314., 314., 806., 0., &model, 1.).unwrap();
        assert_eq!(first.start, 0.);
        assert_eq!(first.length.round(), 88.);
        assert_eq!(first.step(1.), None);
        let bottom = Track::measure(314., 314., 806., 806., &model, 1.).unwrap();
        assert_eq!((bottom.start + bottom.length).round(), 314.);
        assert_eq!(bottom.offset(bottom.start, 0.), 806.);
        assert!(Track::measure(314., 314., 0., 0., &model, 1.).is_none());
    }

    #[test]
    fn page_indicator_uses_measured_extent_and_hides_when_the_page_fits() {
        let model = Model::Indicator {
            content: None,
            keyboard: None,
        };
        assert!(Track::measure(539., 539., 0., 0., &model, 2.).is_none());
        let track = Track::measure(539., 539., 3000., 3000., &model, 2.).unwrap();
        assert_eq!(track.pad, 1.);
        assert!((track.start + track.length - 538.).abs() < 0.01);
    }

    #[test]
    fn both_hover_transitions_terminate_at_a_steady_refresh_rate() {
        for ms in [4, 6, 8, 10, 16, 33] {
            let mut value = 0.;
            let frame = Duration::from_millis(ms);
            for target in [1., 0.] {
                for _ in 0..=EXPAND.as_millis() / frame.as_millis() {
                    value = Interaction::advance(value, target, frame);
                }
                assert_eq!(value, target);
                assert_eq!(Interaction::advance(value, target, frame), target);
            }
        }
        let partial = Interaction::advance(0., 1., EXPAND / 2);
        assert_eq!(partial, 0.5);
        assert_eq!(Interaction::advance(partial, 0., EXPAND / 4), 0.25);
    }

    #[test]
    fn fixed_header_changes_the_track_but_not_the_pages_or_scroll_limit() {
        struct List;
        impl Counted for List {
            fn step(&self, from: f32, forward: bool) -> f32 {
                from + if forward { 24. } else { -24. }
            }
            fn turn(&self, page: f32, from: f32, _: f32, forward: bool) -> f32 {
                from + if forward { page } else { -page }
            }
            fn measure(&self, page: f32, from: f32, reach: f32) -> (f32, f32) {
                (page / (page + reach), from / reach)
            }
            fn place(&self, _: f32, reach: f32, along: f32) -> f32 {
                along * reach
            }
        }
        let model = Model::Items(Rc::new(List));
        let page = 703.5;
        let max = 87. * 28. - page;
        let track = Track::measure(732.5, page, max, 0., &model, 1.).unwrap();
        assert_eq!(track.start, BAND);
        assert_eq!(track.offset(900., 0.), max);
        let down = track.step(700.).unwrap();
        assert_eq!(model.next(0., down, page, max), page);
        let up = track.step(2.).unwrap();
        assert_eq!(model.next(70., up, page, max), 46.);
    }

    #[test]
    fn thumb_drag_is_reversible_and_clamped() {
        for extent in [10., 55., 600., 1500.] {
            for multiple in [1.2, 2., 1000.] {
                let content = extent * multiple;
                let offset = (content - extent) * 0.75;
                let track = Track::new(extent, content, offset).unwrap();
                let grab = track.length * 0.65;
                assert!(
                    (track.offset(track.start + grab, grab) - offset).abs() < 0.00001 * content
                );
                assert_eq!(track.offset(-100., grab), 0.);
                assert_eq!(track.offset(extent + 100., grab), track.reach);
                assert_eq!(track.step(track.start + grab), None);
                assert_eq!(
                    track.step(extent - 1.),
                    Some(Step {
                        forward: true,
                        page: false
                    })
                );
                assert_eq!(
                    track.step(0.),
                    Some(Step {
                        forward: false,
                        page: false
                    })
                );
            }
        }
        assert!(Track::new(200., 200., 0.).is_none());
        assert!(Track::new(0., 80., 0.).is_none());
    }
}
