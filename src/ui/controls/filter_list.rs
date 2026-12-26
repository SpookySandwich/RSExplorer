//! A header dropdown is a single virtual list. Checkbox and label are
//! separate hit targets. The caller owns the checks and preview transaction.
use crate::locale::{Text, tr};
use crate::{check_box, fluent::Theme, list_text, scrollbar, typeahead};
use gpui::{
    App, Bounds, Deferred, FocusHandle, InteractiveElement, KeyDownEvent, MouseButton,
    ParentElement, Pixels, RenderImage, Role, ScrollStrategy, SharedString,
    StatefulInteractiveElement, Styled, UniformListScrollHandle, Window, anchored, deferred, div,
    img, point, px, rgb, transparent_black, uniform_list,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Instant,
};

pub(crate) trait Rows: Clone + 'static {
    fn len(&self) -> usize;
    fn label(&self, index: usize) -> SharedString;
    fn checked(&self, index: usize) -> bool;
}

pub(crate) struct Panel<'a> {
    pub title: SharedString,
    pub rect: Bounds<Pixels>,
    pub focus: &'a FocusHandle,
    pub context: &'static str,
    pub loading: bool,
    pub image: Option<Arc<RenderImage>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    Toggle(usize),
    Choose(usize),
    Accept(Option<usize>),
    Cancel,
    Dismiss,
}
type Callback = Rc<dyn Fn(Event, &mut Window, &mut App)>;

#[derive(Default, Clone)]
pub(crate) struct State {
    cursor: Rc<Cell<Option<usize>>>,
    typing: Rc<RefCell<Option<(String, Instant)>>>,
    width: Rc<Cell<Option<(f32, f32)>>>,
    scroll: UniformListScrollHandle,
}

#[derive(Clone, Copy)]
struct Metrics {
    pitch: f32,
    line: f32,
    gutter: f32,
    width: f32,
    count: usize,
}
impl Metrics {
    fn new(scale: f32, content: f32, limit: f32, height: f32, items: usize) -> Self {
        let line = 1. / scale;
        let pitch = ((16. * scale).round() + 5.) * line;
        let width = (content + 81. + 56. * line).min(limit).max(1.);
        let count = items.min(((height - 6. * line) / pitch).floor().max(1.) as usize);
        Self {
            pitch,
            line,
            gutter: 16. + 16. * line,
            width,
            count,
        }
    }
}

/// Explorer looks no further than the first text that is wider than this, so a long one after it
/// is cut short.
const WIDE_ENOUGH: f32 = 65.;
fn content_width(labels: impl Iterator<Item = f32>) -> f32 {
    let mut widest = 0_f32;
    for width in labels {
        widest = widest.max(width);
        if width > WIDE_ENOUGH {
            break;
        }
    }
    widest
}

impl State {
    fn key(
        &self,
        rows: &impl Rows,
        page: usize,
        event: &KeyDownEvent,
        send: &Callback,
        w: &mut Window,
        cx: &mut App,
    ) {
        let press = &event.keystroke;
        let key = press.key.as_str();
        cx.stop_propagation();
        w.prevent_default();
        let cursor = self.cursor.get();
        if key == "escape" {
            send(Event::Cancel, w, cx);
            return;
        }
        if key == "enter" || press.modifiers.alt && key == "up" {
            send(
                if key == "enter" {
                    Event::Accept(cursor)
                } else {
                    Event::Dismiss
                },
                w,
                cx,
            );
            return;
        }
        let n = rows.len();
        if n == 0 || press.modifiers.alt || press.modifiers.control || press.modifiers.platform {
            return;
        }
        let i = cursor.unwrap_or(0).min(n - 1);
        let next = match key {
            "space" => {
                send(Event::Toggle(i), w, cx);
                return;
            }
            "up" => i.saturating_sub(1),
            "down" => (i + 1).min(n - 1),
            "home" => 0,
            "end" => n - 1,
            "pageup" => i.saturating_sub(page.saturating_sub(1).max(1)),
            "pagedown" => (i + page.saturating_sub(1).max(1)).min(n - 1),
            _ => {
                let Some(letter) = press
                    .key_char
                    .as_deref()
                    .and_then(|s| s.chars().next())
                    .filter(|c| !c.is_control())
                else {
                    return;
                };
                let (prefix, advance) =
                    typeahead::type_prefix(&mut self.typing.borrow_mut(), letter, Instant::now());
                let first = i + usize::from(advance);
                let Some(hit) = (first..first + n)
                    .map(|j| j % n)
                    .find(|&j| typeahead::matches_name(&rows.label(j), &prefix))
                else {
                    return;
                };
                self.select(hit, w);
                return;
            }
        };
        self.typing.borrow_mut().take();
        self.select(next, w);
    }

    fn select(&self, index: usize, window: &mut Window) {
        self.cursor.set(Some(index));
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        window.refresh();
    }

    pub(crate) fn render(
        &self,
        panel: Panel<'_>,
        rows: impl Rows,
        window: &Window,
        send: impl Fn(Event, &mut Window, &mut App) + 'static,
    ) -> Deferred {
        let send: Callback = Rc::new(send);
        let theme = Theme::for_window(window);
        let palette = theme.checklist();
        let scale = window.scale_factor();
        let n = rows.len();
        let screen = window.viewport_size();
        if n > 0 && self.cursor.get().is_none() {
            self.cursor.set(Some(0));
        }
        // Do not scan a long list on the render thread, or measure it again on every change of
        // cursor.
        let width = if let Some((_, width)) = self.width.get().filter(|(dpi, _)| *dpi == scale) {
            width
        } else {
            let mut measure = list_text::Measurer::new(scale);
            let width = content_width((0..n.min(64)).map(|i| {
                let text = rows.label(i);
                measure.as_mut().map_or(120., |m| m.width(&text))
            }));
            if n > 0 {
                self.width.set(Some((scale, width)));
            }
            width
        };
        let top = panel.rect.bottom().max(px(0.));
        let metrics = Metrics::new(
            scale,
            width,
            screen.width.into(),
            (screen.height - top).into(),
            n.max(1),
        );
        let Metrics {
            pitch,
            line,
            gutter,
            width,
            count,
        } = metrics;
        let h = px(pitch * count as f32 + line * 6.);
        let x = panel
            .rect
            .left()
            .clamp(px(0.), (screen.width - px(width)).max(px(0.)));
        let y = top.min((screen.height - h).max(px(0.)));
        let keys = self.clone();
        let keyboard = send.clone();
        let outside = send.clone();
        let key_rows = rows.clone();
        let mut popup = div()
            .id("filter-popup")
            .role(Role::ListBox)
            .aria_label(panel.title.clone())
            .track_focus(panel.focus)
            .key_context(panel.context)
            .occlude()
            .relative()
            .flex()
            .flex_col()
            .py(px(line * 2.))
            .bg(rgb(palette.paper))
            .border(px(line))
            .border_color(rgb(palette.edge))
            .shadow_sm()
            .w(px(width))
            .h(h)
            .on_key_down(move |event, w, cx| keys.key(&key_rows, count, event, &keyboard, w, cx))
            .on_mouse_down_out(move |e, w, cx| {
                if panel.rect.contains(&e.position) {
                    cx.stop_propagation();
                }
                outside(Event::Dismiss, w, cx);
            })
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            });
        if n > 0 {
            let cursor = self.cursor.clone();
            let active = cursor.get();
            let row_width = width - 2. * line - if n > count { 16. } else { 0. };
            let text_width = (row_width - gutter - 16. - 18. * line).max(1.);
            let list = uniform_list("filter-checks", n, move |range, _, _| {
                range
                    .map(|i| {
                        let title = rows.label(i);
                        let checked = rows.checked(i);
                        let focus = active == Some(i);
                        let pick = send.clone();
                        let toggle = send.clone();
                        let track = cursor.clone();
                        let choose = check_box::check_box(
                            title.clone(),
                            check_box::Choice::All(checked),
                            move |_, w, cx| {
                                track.set(None);
                                toggle(Event::Toggle(i), w, cx);
                            },
                        );
                        let mut value = div()
                            .id("value")
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .items_center()
                            .pl(px(5. * line))
                            .gap(px(6. * line))
                            .rounded(px(2. * line))
                            .border(px(line))
                            .border_color(transparent_black())
                            .on_click(move |_, w, cx| {
                                cx.stop_propagation();
                                pick(Event::Choose(i), w, cx);
                            });
                        if focus {
                            value = value
                                .bg(rgb(palette.selected))
                                .border_color(rgb(palette.outline));
                        } else {
                            value = value.hover(move |style| style.bg(rgb(palette.hover)));
                        }
                        let mark = div()
                            .flex_none()
                            .size(px(16.))
                            .children(panel.image.clone().map(|image| img(image).size(px(16.))));
                        div()
                            .id(("filter-row", i))
                            .role(Role::ListItem)
                            .aria_label(title.clone())
                            .aria_selected(focus)
                            .flex()
                            .items_center()
                            .relative()
                            .w(px(row_width))
                            .h(px(pitch))
                            .pr(px(2. * line))
                            .overflow_hidden()
                            .child(
                                div()
                                    .relative()
                                    .flex_none()
                                    .w(px(gutter))
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .pl(px((8. * line - 1.5).max(0.)))
                                    .child(choose),
                            )
                            .child(value.child(mark).child(list_text::label(
                                title,
                                text_width,
                                if focus && theme.contrast() {
                                    theme.selection_ink(true)
                                } else {
                                    palette.ink
                                },
                                if focus {
                                    palette.selected
                                } else {
                                    palette.paper
                                },
                            )))
                    })
                    .collect::<Vec<_>>()
            })
            .track_scroll(&self.scroll)
            .h(px(pitch * count as f32))
            .w_full();
            let handle = self.scroll.0.borrow().base_handle.clone();
            popup = popup
                .child(list)
                .children(scrollbar::thumb_of(&handle, f64::from(pitch) * n as f64));
        } else {
            popup = popup.child(
                div()
                    .pl(px(6.))
                    .text_size(px(12.))
                    .text_color(rgb(theme.muted))
                    .child(if panel.loading {
                        tr(Text::WorkingOnIt)
                    } else {
                        ""
                    }),
            );
        }
        deferred(
            anchored()
                .position(point(x, y))
                .child(crate::native_view::over(popup, 0.)),
        )
        .with_priority(2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checklist_keeps_physical_margins_and_clips_long_columns() {
        let base = Metrics::new(1., 29., 1280., 720., 3);
        let scaled = Metrics::new(2., 29., 1280., 720., 3);
        assert_eq!((base.width, base.pitch, base.gutter), (166., 21., 32.));
        assert_eq!(
            (scaled.width, scaled.pitch, scaled.gutter),
            (138., 18.5, 24.)
        );
        let short = Metrics::new(2., 1100., 160., 90., 100000);
        assert_eq!((short.width, short.count), (160., 4));
        // As many as fit above the window's edge.
        assert_eq!(Metrics::new(2., 29., 1400., 738., 60).count, 39);
    }

    /// As recorded from Explorer at 200%, in points.
    #[test]
    fn the_first_wide_label_sets_the_width() {
        let width = |labels: &[f32]| content_width(labels.iter().copied());
        // Application, BIN File, Chrome HTML Document, and much longer ones after it.
        assert_eq!(width(&[60., 41., 137., 126.5, 243.]), 137.);
        // Empty (0 KB), Tiny (0 - 16 KB), Small (16 KB - 1 MB).
        assert_eq!(width(&[68., 82., 110.]), 68.);
        assert_eq!(width(&[29., 22.5, 29., 30.5]), 30.5);
        assert_eq!(width(&[]), 0.);
    }
}
