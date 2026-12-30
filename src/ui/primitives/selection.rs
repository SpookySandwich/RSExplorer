//! The mark Explorer paints on the row it has selected.
//!
//! A selected row takes a fill and a hairline edge round it, the edge one device pixel wide at
//! any scaling. Explorer has two fills for it: #333333 in a #2A2A2A edge while the list or pane
//! is not the thing being used, and, once it is, #505050 in a #C3C3C3 edge for the row the
//! keyboard is on and #626262 in a #60CDFF edge for the rest of a multiple selection — that
//! blue whatever the user's accent colour. A list with the keyboard but nothing selected rings
//! the row it clicks to in #F3F3F3. The translucent inner line appears
//! #1D1D1D on the resting surface and #2E2E2E over a Content divider.
//!
//! The file view uses the Windows ItemsView selection image. The same solid
//! colors supply text rendering and serve when Windows has no usable part.
//!
//! In a contrast theme there are only the theme's own colours, by the table in Windows' high
//! contrast style (aerolite.msstyles): a chosen row is the highlight in an edge of the button
//! text, in use or not; the one with the keyboard or the pointer has the button text behind it;
//! and a row that is not chosen only gets the edge. All corners are square.

use crate::{fluent::Theme, theme_glyph::item::Part};
use gpui::{
    BorderStyle, DispatchPhase, Div, HitboxBehavior, IntoElement, MouseMoveEvent, ParentElement,
    Pixels, Styled, Window, canvas, div, px, quad, rgb,
};
use std::{collections::BTreeSet, ops::DerefMut};

/// Pointer clicks, keyboard focus and Space have different effects on an
/// existing set of selected items. Keep this rule common to every item view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Replace,
    Focus,
    Toggle,
    Add,
    Range { keep: bool },
}
impl Change {
    pub(crate) fn select(ctrl: bool, shift: bool, moving: bool) -> Self {
        if shift {
            Self::Range { keep: ctrl }
        } else if !ctrl {
            Self::Replace
        } else if moving {
            Self::Focus
        } else {
            Self::Toggle
        }
    }
    pub(crate) fn space(ctrl: bool, shift: bool) -> Self {
        if !ctrl && !shift {
            Self::Add
        } else {
            Self::select(ctrl, shift, false)
        }
    }
    pub(crate) fn apply(
        self,
        index: usize,
        selected: &mut (impl DerefMut<Target = BTreeSet<usize>> + Default),
        cursor: &mut Option<usize>,
        anchor: &mut Option<usize>,
        visible: impl Fn(usize) -> bool,
    ) {
        match self {
            Self::Focus => {}
            Self::Range { keep } => {
                let from = *anchor.get_or_insert_with(|| {
                    cursor.unwrap_or_else(|| (0..=index).find(|&i| visible(i)).unwrap_or(index))
                });
                if !keep {
                    *selected = Default::default();
                }
                selected.extend((from.min(index)..=from.max(index)).filter(|&i| visible(i)));
            }
            Self::Toggle => {
                if !selected.remove(&index) {
                    selected.insert(index);
                }
                *anchor = Some(index);
            }
            Self::Add if selected.contains(&index) => {}
            Self::Add | Self::Replace => {
                if self == Self::Replace {
                    *selected = Default::default();
                }
                selected.insert(index);
                *anchor = Some(index);
            }
        }
        *cursor = Some(index);
    }
}

/// Each pointer update compares the current rectangle with the original
/// selection, including when a scrolling view reveals new rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BandMode {
    Replace,
    Add,
    Toggle,
}
impl BandMode {
    pub(crate) fn new(ctrl: bool, shift: bool) -> Self {
        if ctrl {
            Self::Toggle
        } else if shift {
            Self::Add
        } else {
            Self::Replace
        }
    }

    /// The first touched item anchors the next Shift selection. The keyboard
    /// focus stays independent even when the rectangle no longer covers it.
    pub(crate) fn combine(
        self,
        base: &BTreeSet<usize>,
        touched: BTreeSet<usize>,
    ) -> (BTreeSet<usize>, Option<usize>) {
        let first = touched.first().copied();
        let selected = match self {
            Self::Replace => touched,
            Self::Toggle => base.symmetric_difference(&touched).copied().collect(),
            Self::Add => base.union(&touched).copied().collect(),
        };
        (selected, first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shift_adds_a_band_and_control_toggles_even_with_shift() {
        let initial = BTreeSet::from([0, 1, 9]);
        for (ctrl, shift, expected) in [
            (false, false, vec![1, 2, 4, 5]),
            (false, true, vec![0, 1, 2, 4, 5, 9]),
            (true, false, vec![0, 2, 4, 5, 9]),
            (true, true, vec![0, 2, 4, 5, 9]),
        ] {
            let (set, anchor) = BandMode::new(ctrl, shift).combine(&initial, [5, 4, 2, 1].into());
            assert_eq!(set.into_iter().collect::<Vec<_>>(), expected);
            assert_eq!(anchor, Some(1));
        }
    }
    #[test]
    fn the_pointer_lifts_a_chosen_item_of_a_list_that_is_not_used() {
        assert!(looks_used(true, false, true));
        assert!(!looks_used(true, false, false));
        assert!(!looks_used(false, false, true));
        assert!(looks_used(true, true, false));
    }
    #[test]
    fn focus_ranges_and_space_share_the_same_visible_anchor() {
        let mut items = Box::<BTreeSet<usize>>::default();
        let mut cursor = None;
        let mut anchor = None;
        macro_rules! check{
            ($action:expr,$index:literal,[$($selected:expr),*]) => {{
                $action.apply($index,&mut items,&mut cursor,&mut anchor,|i|i>0 && i!=4);
                assert_eq!(*items,BTreeSet::from([$($selected),*]));
                assert_eq!(cursor,Some($index));
            }}
        }
        check!(Change::select(false, true, true), 3, [1, 2, 3]);
        check!(Change::space(false, false), 3, [1, 2, 3]);
        check!(Change::select(true, false, true), 5, [1, 2, 3]);
        check!(Change::space(false, true), 5, [1, 2, 3, 5]);
        check!(Change::space(true, false), 5, [1, 2, 3]);
        check!(Change::select(true, true, true), 6, [1, 2, 3, 5, 6]);
        check!(Change::select(false, true, true), 7, [5, 6, 7]);
        check!(Change::select(true, false, true), 2, [5, 6, 7]);
        check!(Change::space(false, false), 2, [2, 5, 6, 7]);
        check!(Change::select(false, true, true), 3, [2, 3]);
    }
}

/// Unfocused selection edge.
const EDGE: u32 = 0x2A2A2A;
/// The fill of the selected row the keyboard is on, in the list being used.
const LIFTED: u32 = 0x505050;
/// The edge round the lifted fill.
const LIFTED_EDGE: u32 = 0xC3C3C3;
/// The fill of the rest of a multiple selection, in the list being used.
const ALONGSIDE: u32 = 0x626262;
/// The edge round that fill.
const ALONGSIDE_EDGE: u32 = 0x60CDFF;
/// The ring round the row a list with the keyboard clicks to when nothing is selected.
const CURSOR_EDGE: u32 = 0xF3F3F3;
/// The line inside that ring.
const CURSOR_LINING: u32 = 0x1D1D1D;
/// White at 4/255 coverage reproduces both measured surfaces. A solid
/// stroke would erase the Content divider behind the keyboard cursor.
const ITEM_LINING: u32 = 0xFFFFFF04;

/// The ItemsView list surface uses stronger pointer feedback than
/// the navigation rail or the buttons in a command bar.
pub(crate) fn item_hover(theme: Theme) -> u32 {
    if theme.contrast() {
        theme.button_face
    } else if theme.dark() {
        0x4D4D4D
    } else {
        0xE5F3FF
    }
}

/// The same brush goes to the selection layer and hinted list text.
pub(crate) fn colors(theme: Theme, cursor: bool, active: bool) -> (u32, u32) {
    if theme.contrast() {
        return if active && cursor {
            (theme.button_ink, theme.accent_tint)
        } else {
            (theme.selected, theme.button_ink)
        };
    }
    match (theme.dark(), cursor, active) {
        (true, true, true) => (LIFTED, LIFTED_EDGE),
        (true, false, true) => (ALONGSIDE, ALONGSIDE_EDGE),
        (true, _, false) => (theme.inactive_selected, EDGE),
        (false, true, true) => (theme.selected, 0x000000),
        (false, false, true) => (theme.selected, 0x0078D4),
        (false, _, false) => (0xD9D9D9, 0x949494),
    }
}

/// One device pixel, however the window is scaled.
pub(crate) fn hairline(window: &Window) -> Pixels {
    px(1. / window.scale_factor())
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Corners {
    Point,
    /// The file list's curvature is fixed in physical pixels at every DPI.
    Item,
}

impl Corners {
    fn radius(self, window: &Window) -> Pixels {
        match self {
            Self::Point => px(1.),
            Self::Item => hairline(window) * 2.,
        }
    }
}

/// Rows and their individual properties use the same one-pixel keyboard
/// outline. On a plain background the inner hairline separates it from ink.
pub(crate) fn outline(selected: bool, corners: Corners, window: &Window) -> Div {
    let edge = hairline(window);
    let theme = Theme::for_window(window);
    let dark = theme.dark() && !theme.contrast();
    let round = corners.radius(window);
    let mark = div()
        .absolute()
        .rounded(round)
        .border(edge)
        .border_color(rgb(if dark {
            CURSOR_EDGE
        } else {
            theme.selection_ink(selected)
        }));
    if selected {
        mark
    } else {
        mark.child(
            div()
                .size_full()
                .rounded(if corners == Corners::Item {
                    edge
                } else {
                    px(1.)
                })
                .border(edge)
                .border_color(match (dark, corners) {
                    (true, Corners::Item) => gpui::rgba(ITEM_LINING),
                    (true, _) => rgb(CURSOR_LINING),
                    (false, _) => rgb(theme.surface),
                }),
        )
    }
}

/// The mark under a row, or nothing when the row is neither selected nor the one the pointer or
/// keyboard is on.
///
/// `selected` is the row's place in the selection, `lifted` the row the pointer or the keyboard
/// is on, and `in_use` whether the list or pane holding it is the thing being used.
pub(crate) fn marks(
    selected: bool,
    lifted: bool,
    in_use: bool,
    corners: Corners,
    window: &Window,
) -> Option<Div> {
    if !selected {
        return (lifted && in_use).then(|| outline(false, corners, window));
    }
    let (fill, edge_colour) = colors(Theme::for_window(window), lifted, in_use);
    let round = corners.radius(window);
    Some(
        div()
            .absolute()
            .rounded(round)
            .border(hairline(window))
            .border_color(rgb(edge_colour))
            .bg(rgb(fill)),
    )
}

/// What a group's heading wears: nothing at rest, a fill under the pointer, the ring where the
/// keyboard is, and the look of a chosen item once it is closed and chosen. The arrow at its start
/// is `lead` wide and lights by itself.
pub(crate) fn heading(chosen: bool, focused: bool, active: bool, lead: f32) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            let mut words = bounds;
            words.origin.x += px(lead);
            words.size.width -= px(lead);
            window.insert_hitbox(words, HitboxBehavior::Normal)
        },
        move |bounds, words, window, cx| {
            let hot = words.is_hovered(window);
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, _| {
                if phase == DispatchPhase::Bubble && words.is_hovered(window) != hot {
                    window.refresh();
                }
            });
            let part = if chosen {
                Part::Closed { active, hot }
            } else if focused {
                Part::Focus { hot }
            } else if hot {
                Part::Heading
            } else {
                return;
            };
            let theme = Theme::for_window(window);
            if theme.contrast() {
                window.paint_quad(quad(
                    bounds,
                    px(0.),
                    rgb(theme.button_face),
                    hairline(window),
                    rgb(theme.button_ink),
                    BorderStyle::Solid,
                ));
            } else if !part.paint(bounds, window, cx) {
                let (fill, edge) = if chosen {
                    colors(theme, true, active)
                } else {
                    let fill = if hot {
                        item_hover(theme)
                    } else {
                        theme.surface
                    };
                    (fill, if focused { theme.text } else { fill })
                };
                window.paint_quad(quad(
                    bounds,
                    px(0.),
                    rgb(fill),
                    hairline(window),
                    rgb(edge),
                    BorderStyle::Solid,
                ));
            }
        },
    )
    .absolute()
    .inset_0()
}

/// The fill the ring of an item that is not chosen has under the pointer.
pub(crate) fn ringed_hover(theme: Theme) -> u32 {
    if theme.dark() || theme.contrast() {
        item_hover(theme)
    } else {
        0xD9EEFF
    }
}

/// The keyboard is on an item that is not chosen. In a contrast theme the pointer leaves the same.
fn ring(hot: bool, window: &Window) -> Div {
    let theme = Theme::for_window(window);
    if theme.contrast() {
        return div()
            .absolute()
            .border(hairline(window))
            .border_color(rgb(theme.button_ink))
            .bg(rgb(theme.button_face));
    }
    div().absolute().child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                if !(Part::Focus { hot }).paint(bounds, window, cx) {
                    window.paint_quad(quad(
                        bounds,
                        Corners::Item.radius(window),
                        gpui::transparent_black(),
                        hairline(window),
                        rgb(if theme.dark() {
                            CURSOR_EDGE
                        } else {
                            theme.text
                        }),
                        BorderStyle::Solid,
                    ));
                }
            },
        )
        .absolute()
        .inset_0(),
    )
}

/// Under the pointer a chosen item looks the same whether or not its list is being used.
pub(crate) fn looks_used(selected: bool, active: bool, hot: bool) -> bool {
    active || selected && hot
}

/// Keep the hover layer alive when a press changes the selection. The
/// unselected cursor is a separate outline so it survives a hover fade.
pub(crate) fn item(
    selected: bool,
    cursor: bool,
    active: bool,
    hot: bool,
    window: &Window,
) -> (Div, Option<Div>) {
    let theme = Theme::for_window(window);
    let radius = if theme.contrast() {
        px(0.)
    } else {
        Corners::Item.radius(window)
    };
    if !selected {
        let ring = (cursor && active || theme.contrast() && hot).then(|| ring(hot, window));
        return (div().absolute().rounded(radius), ring);
    }

    let (fill, border) = colors(theme, cursor, active);
    let part = match (active, cursor) {
        (false, _) => Part::Inactive,
        (true, true) => Part::Current,
        (true, false) => Part::Selected,
    };
    let mark = div().absolute().child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                if theme.contrast() || !part.paint(bounds, window, cx) {
                    window.paint_quad(quad(
                        bounds,
                        radius,
                        rgb(fill),
                        hairline(window),
                        rgb(border),
                        BorderStyle::Solid,
                    ));
                }
            },
        )
        .absolute()
        .inset_0(),
    );
    (mark, None)
}
