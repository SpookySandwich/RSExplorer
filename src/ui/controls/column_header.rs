//! A column strip owns its press, drag, divider, and keyboard targets.
//! The caller supplies stable field keys and records any layout changes.
use crate::locale::{Text, tr};
use crate::{
    check_box, fluent::Theme, focus, list_text, motion, selection, splitter, theme_glyph::Glyph,
};
use gpui::{
    App, Bounds, ClickEvent, Context, DispatchPhase, InteractiveElement, IntoElement, MouseButton,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, Role,
    StatefulInteractiveElement, Styled, Window, canvas, div, point, prelude::FluentBuilder, px,
    rgb, transparent_black,
};
use std::{cell::Cell, hash::Hash, rc::Rc};

/// The shell specifies its defaults in character cells, while custom
/// widths are in points. Measure both in the current window's scale.
pub(crate) fn width(characters: u16, scale: f32) -> f32 {
    let step = if scale <= 1. { 8. } else { 9. };
    (f32::from(characters) * step * scale).round() / scale
}

pub(crate) fn height(scale: f32) -> f32 {
    if scale <= 1. { 25. } else { 26. }
}

// The header stays fixed. Its following space scrolls away with the
// first file, so partial icons can reach the bottom of the header.
pub(crate) const ROW_SPACE: f32 = 4.;
pub(crate) fn row_offset(scale: f32) -> f32 {
    height(scale) - 25.
}

pub(crate) fn row_gap(scale: f32) -> f32 {
    ROW_SPACE - row_offset(scale)
}

/// The shell counts the list margin in the first column. The rendered
/// cell excludes that space because the viewport supplies it.
pub(crate) const MAX_WIDTH: f32 = 2048.;
pub(crate) fn custom_width(value: f32, first: bool) -> f32 {
    value.clamp(least_width(first, 1.), MAX_WIDTH)
}

/// No column gets narrower than ten characters.
fn least_width(first: bool, scale: f32) -> f32 {
    let leading = if first {
        crate::item_view::panel::PADDING
    } else {
        0.
    };
    width(10, scale) - leading
}

pub(crate) fn fit_label(label: f32, first: bool, checks: bool, scale: f32) -> f32 {
    let padding = if first {
        52. - crate::item_view::panel::PADDING + check_box::inset(checks)
    } else {
        28.
    };
    (label + padding).clamp(least_width(first, scale), MAX_WIDTH)
}

pub(crate) struct Column<K> {
    pub field: K,
    /// Tells screen readers and scripts which property it is, in every language.
    pub id: gpui::SharedString,
    pub label: gpui::SharedString,
    pub width: f32,
    pub sorted: Option<bool>,
    pub fixed: bool,
    pub filtered: bool,
    pub open: bool,
}
pub(crate) struct Strip<K> {
    pub id: &'static str,
    pub context: &'static str,
    pub columns: Vec<Column<K>>,
    pub select_all: Option<bool>,
    pub compact: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct MenuRequest<K> {
    pub field: Option<K>,
    pub position: Point<Pixels>,
    pub keyboard: bool,
}

pub(crate) enum Event<K> {
    Sort(K),
    Resize(K, f32),
    Fit(K),
    Reorder(K, K, bool),
    Menu(MenuRequest<K>),
    Filter(K, Bounds<Pixels>, bool),
    SelectAll(bool),
}
#[derive(Clone, Copy)]
struct Gesture<K> {
    field: K,
    start: Point<Pixels>,
    pointer: Option<Point<Pixels>>,
}
#[derive(Clone, Copy)]
struct Region<K> {
    field: K,
    x: f32,
    width: f32,
    fixed: bool,
}

fn target<K: Copy>(regions: &[Region<K>], x: f32) -> Option<(K, bool, f32)> {
    let mut right = None;
    for item in regions.iter().filter(|item| !item.fixed) {
        if x < item.x + 0.5 * item.width {
            return Some((item.field, false, item.x));
        }
        right = Some((item.field, true, item.x + item.width));
    }
    right
}

/// The ink of a heading and what it rests on. A contrast theme tells the sorted column by its
/// colours, and one that is lit by changing the button's two colours round.
fn colors(theme: Theme, sorted: bool, lit: bool) -> (u32, u32) {
    match (theme.contrast(), sorted, lit) {
        (false, ..) => (theme.column_ink(), theme.surface),
        (_, _, true) => (theme.on_accent, theme.button_ink),
        (_, true, _) => (theme.on_accent, theme.selected),
        _ => (theme.button_ink, theme.button_face),
    }
}

pub(crate) fn strip<K: Copy + Eq + Hash + 'static, E: Render + 'static>(
    model: Strip<K>,
    row: &focus::Row,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<E>,
    event: impl Fn(Event<K>, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let Strip {
        id,
        context,
        columns,
        select_all,
        compact,
    } = model;
    let event = Rc::new(event);
    row.layout(
        columns.len(),
        columns
            .iter()
            .position(|column| column.sorted.is_some())
            .unwrap_or(0),
        cx,
    );
    let state = window.use_keyed_state((id, cx.entity_id()), cx, |_, _| {
        Rc::new(Cell::new(None::<Gesture<K>>))
    });
    let gesture = state.read(cx).clone();
    let mut x = 0.;
    let regions = columns
        .iter()
        .map(|c| {
            let region = Region {
                field: c.field,
                x,
                width: c.width,
                fixed: c.fixed,
            };
            x += c.width;
            region
        })
        .collect::<Vec<_>>();
    let draw = gesture.get();
    let moving = gesture.clone();
    let released = gesture.clone();
    let rearrange = event.clone();
    let menu = event.clone();
    let capture = canvas(
        |_, _, _| (),
        move |area, _, window, _| {
            if let Some(p) = draw.and_then(|d| d.pointer)
                && let Some((_, _, x)) = target(&regions, (p.x - area.left()).into())
            {
                let x = area.left() + px(x - 1.);
                let indicator =
                    Bounds::new(point(x, area.top()), gpui::size(px(2.), area.size.height));
                window.paint_quad(gpui::fill(indicator, rgb(theme.accent_tint)));
            }
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let Some(mut drag) = moving.get() else {
                    return;
                };
                if e.pressed_button != Some(MouseButton::Left) {
                    moving.set(None);
                    if drag.pointer.is_some() {
                        w.refresh();
                    }
                    return;
                }
                if drag.pointer.is_some() || (drag.start.x - e.position.x).abs() >= px(4.) {
                    drag.pointer = Some(e.position);
                    moving.set(Some(drag));
                    cx.stop_propagation();
                    w.refresh();
                }
            });
            window.on_mouse_event(move |e: &MouseUpEvent, phase, w, cx| {
                if phase != DispatchPhase::Capture || e.button != MouseButton::Left {
                    return;
                }
                let Some(drag) = released.take().filter(|drag| drag.pointer.is_some()) else {
                    return;
                };
                cx.stop_propagation();
                if e.position.y >= area.top() - px(30.)
                    && e.position.y <= area.bottom() + px(30.)
                    && let Some((to, after, _)) =
                        target(&regions, (e.position.x - area.left()).into())
                {
                    rearrange(Event::Reorder(drag.field, to, after), w, cx);
                }
                w.refresh();
            });
        },
    )
    .absolute()
    .size_full();
    let height = height(window.scale_factor());
    let mut strip = div()
        .id(id)
        .role(Role::Header)
        .aria_label(tr(Text::Header))
        .relative()
        .w_full()
        .h(px(height))
        .flex()
        .flex_none()
        .bg(rgb(theme.surface))
        .text_color(rgb(theme.secondary_text))
        .text_size(px(12.))
        .on_mouse_down(MouseButton::Right, move |e, w, cx| {
            cx.stop_propagation();
            menu(
                Event::Menu(MenuRequest {
                    field: None,
                    position: e.position,
                    keyboard: false,
                }),
                w,
                cx,
            );
        })
        .on_click(|_, _, cx| cx.stop_propagation());
    let hairline = selection::hairline(window);
    // Paint every grip above both of its neighbors. A strip laid out as
    // cell-grip-cell otherwise loses the trailing half of each hit target.
    let mut grips = Vec::new();
    let mut edge = 0.;
    for (index, column) in columns.into_iter().enumerate() {
        let Column {
            field,
            id: property,
            label,
            width,
            filtered,
            open,
            sorted,
            fixed,
        } = column;
        let key = motion::key(id, (cx.entity_id(), field));
        // The pointer is on a heading that is held as well, until the heading is carried away.
        let held = draw.is_some_and(|drag| drag.field == field && drag.pointer.is_none());
        let hover = motion::state(cx, key) || held;
        let focused = row.focused(index, window);
        let offset = if index == 0 {
            crate::item_view::panel::PADDING
        } else {
            0.
        };
        let check = select_all.filter(|_| index == 0);
        // Compact view has the first label over the icons rather than the names.
        let lead = if compact { 11. } else { 24. };
        let inset = if index == 0 { lead } else { 5. };
        let indent = if check.is_some() {
            check_box::WIDTH
        } else {
            0.
        };
        // Windows' dark headings have no drawing for a filter, so nothing tells of one there.
        let blank = filtered && !open && theme.dark() && !theme.contrast();
        let carried = draw.is_some_and(|drag| drag.pointer.is_some());
        let dropdown = filtered && !blank || open || focused || hover && !carried;
        let available = width - inset - indent - if dropdown { 19. } else { 9. };
        let lit = focused || open || hover;
        let (ink, paper) = colors(theme, sorted.is_some(), lit);
        let menu = event.clone();
        let sort = event.clone();
        let keyboard = event.clone();
        let begin = gesture.clone();
        let area = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let position = area.clone();
        let button = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let keyboard_rect = button.clone();
        let hit = button.clone();
        let measure = area.clone();
        let status = match (sorted, filtered) {
            (Some(false), false) => Some(Text::SortedAscending),
            (Some(false), true) => Some(Text::SortedAscendingFiltered),
            (Some(true), false) => Some(Text::SortedDescending),
            (Some(true), true) => Some(Text::SortedDescendingFiltered),
            (None, true) => Some(Text::Filtered),
            (None, false) => None,
        };
        let mut cell = div()
            .id(("header-cell", key))
            .key_context(context)
            .role(Role::ColumnHeader)
            .aria_label(label.clone())
            .accessibility_id(property)
            .aria_column_index(index)
            .aria_expanded(open)
            .a11y_synthetic_children(move |tree| {
                if let Some(status) = status {
                    tree.parent_node().set_state_description(tr(status));
                }
            })
            .relative()
            .flex_none()
            .ml(px(-offset))
            .w(px(width + offset - 1.))
            .h_full()
            .flex()
            .items_center()
            .pl(px(offset + inset + indent))
            .border_1()
            .border_color(transparent_black())
            .overflow_hidden()
            .when(theme.contrast(), |cell| cell.bg(rgb(paper)))
            .on_hover(motion::tracker(key, cx.weak_entity()))
            .active(move |s| s.bg(rgb(theme.column_pressed())))
            .on_mouse_down(MouseButton::Right, move |e, w, cx| {
                cx.stop_propagation();
                menu(
                    Event::Menu(MenuRequest {
                        field: Some(field),
                        position: e.position,
                        keyboard: false,
                    }),
                    w,
                    cx,
                );
            })
            .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                cx.stop_propagation();
                if !fixed {
                    begin.set(Some(Gesture {
                        field,
                        start: e.position,
                        pointer: None,
                    }));
                }
            })
            .on_click(move |click: &ClickEvent, w, cx| {
                cx.stop_propagation();
                if let ClickEvent::Mouse(m) = click
                    && ((m.down.position.x - m.up.position.x).abs() > px(3.)
                        || (m.down.position.y - m.up.position.y).abs() > px(3.))
                {
                    return;
                }
                if click.standard_click() {
                    sort(Event::Sort(field), w, cx);
                }
            })
            .on_key_down(move |e, w, cx| {
                let key = &e.keystroke;
                let bounds = position.get();
                match key.key.as_str() {
                    "menu" | "f10" if key.key == "menu" || key.modifiers.shift => {
                        cx.stop_propagation();
                        keyboard(
                            Event::Menu(MenuRequest {
                                field: Some(field),
                                position: bounds.origin + point(px(12.), px(18.)),
                                keyboard: true,
                            }),
                            w,
                            cx,
                        );
                    }
                    "down"
                        if !key.modifiers.control
                            && !key.modifiers.platform
                            && !key.modifiers.shift =>
                    {
                        cx.stop_propagation();
                        keyboard(Event::Filter(field, keyboard_rect.get(), true), w, cx);
                    }
                    _ => {}
                }
            })
            .child(
                canvas(|_, _, _| (), move |b, _, _, _| measure.set(b))
                    .absolute()
                    .inset_0(),
            )
            .child(div().min_w_0().truncate().child(list_text::label(
                label.clone(),
                available.max(1.),
                ink,
                paper,
            )));
        if let Some(checked) = check {
            let toggle = event.clone();
            cell = cell.child(
                check_box::check_box(
                    tr(Text::SelectAll),
                    check_box::Choice::All(checked),
                    move |_, w, cx| {
                        toggle(Event::SelectAll(!checked), w, cx);
                    },
                )
                .absolute()
                .left(px(offset + 16.))
                .top(px((height - check_box::WIDTH) * 0.5 - 1.)),
            );
        }
        if let Some(descending) = sorted {
            // The header owns the topmost device pixel. Center over the
            // complete field, allowing for the leading name gutter and grip.
            let leading = if index == 0 { lead - 5. } else { 0. };
            cell = cell.child(
                div()
                    .absolute()
                    .top(px(-1.))
                    .left(px(leading + offset))
                    .right(px(-1.))
                    .flex()
                    .justify_center()
                    .child(crate::theme_glyph::Glyph::Sort { descending }),
            );
        }
        // Keep the split-button target alive even when its ink is
        // hidden. A move followed immediately by a click must not sort.
        let show = event.clone();
        if window.is_a11y_active() {
            let (expand, rect) = (event.clone(), button.clone());
            cell = cell.on_a11y_action(gpui::AccessibleAction::Expand, move |_, w, cx| {
                expand(Event::Filter(field, rect.get(), true), w, cx);
            });
        }
        let mut drop = div()
            .id("filter")
            .absolute()
            .top(px(-1.))
            .right(px(-2.))
            .w(px(16.))
            .h(px(height))
            .flex()
            .justify_center()
            .items_center()
            .role(Role::Button)
            .accessibility_id("DropDown")
            .aria_label(tr(if filtered {
                Text::FilterDropdownFiltered
            } else {
                Text::FilterDropdown
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |click, w, cx| {
                cx.stop_propagation();
                show(
                    Event::Filter(field, button.get(), click.is_keyboard()),
                    w,
                    cx,
                );
            })
            .child(
                canvas(|_, _, _| (), move |rect, _, _, _| hit.set(rect))
                    .absolute()
                    .inset_0(),
            );
        if dropdown {
            // In a contrast theme the arrow keeps the button's own colours.
            let (over, held) = if theme.contrast() {
                (theme.button_face, theme.button_face)
            } else {
                (theme.column_hover(), theme.column_pressed())
            };
            drop = drop
                .when(theme.contrast(), |drop| drop.bg(rgb(theme.button_face)))
                .hover(move |s| s.bg(rgb(over)))
                .active(move |s| s.bg(rgb(held)))
                .children((!blank).then_some(Glyph::Dropdown {
                    filtered: filtered && !open,
                    hot: hover,
                }));
        }
        if dropdown || theme.contrast() {
            // A contrast theme tells the two parts of a heading apart at rest as well.
            let rule = if theme.contrast() && lit {
                theme.accent_tint
            } else {
                theme.column_rule
            };
            drop = drop.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(hairline)
                    .bg(rgb(rule)),
            );
        }
        cell = cell.child(drop);
        if focused || open {
            // Header focus uses the native thin outline, unlike a toolbar button.
            cell = cell.child(
                div()
                    .absolute()
                    .top(px(-1.))
                    .bottom(px(-1.))
                    .left(px(-1.))
                    .right(px(-1.))
                    .rounded(hairline * 2.)
                    .border(hairline)
                    .border_color(rgb(theme.list_ink)),
            );
        }
        let resize = event.clone();
        let least = least_width(index == 0, window.scale_factor());
        let grip = splitter::grip(
            ("header-grip", key),
            width,
            window,
            cx,
            move |width, reset, w, cx| {
                resize(
                    if reset {
                        Event::Fit(field)
                    } else {
                        Event::Resize(field, width.max(least))
                    },
                    w,
                    cx,
                );
            },
        );
        edge += width;
        grips.push(
            grip.absolute()
                .left(px(edge - 4.))
                .top_0()
                .h(px(height))
                .w(px(7.))
                .occlude(),
        );
        strip = strip
            .child(motion::fade(
                row.item(cell, index),
                key,
                lit,
                theme.column_hover(),
            ))
            .child(
                div()
                    .id(("divider", key))
                    .relative()
                    .flex_none()
                    .w(px(1.))
                    .h_full()
                    .flex()
                    .justify_end()
                    .child(div().w(hairline).h_full().bg(rgb(theme.column_rule))),
            );
    }
    // Windows' contrast style rules the headings off above and below.
    let rules = theme.contrast().then(|| {
        div()
            .absolute()
            .inset_0()
            .border_t(hairline)
            .border_b(hairline)
            .border_color(rgb(theme.button_ink))
    });
    strip
        .child(div().flex_1())
        .children(rules)
        .children(grips)
        .child(capture)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resize_and_fit_count_the_same_leading_margin() {
        let inset = crate::item_view::panel::PADDING;
        assert_eq!(custom_width(6., true) + inset, 80.);
        assert_eq!(custom_width(6., false), 80.);
        assert_eq!(fit_label(32., true, false, 1.) + inset, 84.);
        assert_eq!(fit_label(75., false, false, 1.), 103.);
        assert_eq!(fit_label(20., false, false, 1.), 80.);
        assert_eq!(fit_label(20., false, false, 2.), 90.);
        assert_eq!(fit_label(20., true, false, 2.) + inset, 90.);
    }
    #[test]
    fn crossing_midpoints_never_inserts_before_a_fixed_column() {
        let rows = [
            Region {
                field: 0,
                x: 0.,
                width: 90.,
                fixed: true,
            },
            Region {
                field: 1,
                x: 90.,
                width: 70.,
                fixed: false,
            },
            Region {
                field: 2,
                x: 160.,
                width: 110.,
                fixed: false,
            },
        ];
        assert_eq!(target(&rows, -10.), Some((1, false, 90.)));
        assert_eq!(target(&rows, 125.), Some((2, false, 160.)));
        assert_eq!(target(&rows, 300.), Some((2, true, 270.)));
    }
}
