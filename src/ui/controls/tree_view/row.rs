//! A tree row has two targets. The disclosure gutter only expands a branch.
//! Use the painted icon edge so nested and narrow trees share the same hit test.
use super::HEIGHT;
use crate::{
    fluent::Theme,
    list_text, motion,
    selection::{self, Corners},
    theme_glyph::Glyph,
};
use gpui::{
    AnyElement, App, ClickEvent, Div, InteractiveElement, IntoElement, MouseButton, MouseUpEvent,
    ParentElement, Pixels, Render, Role, SharedString, Stateful, StatefulInteractiveElement,
    Styled, WeakEntity, Window, div, px, rgb,
};
use std::{cell::Cell, rc::Rc};

/// The native tree keeps some distances in pixels at every scale: a label's distance from its
/// icon, part of the arrow's from the icon, and part of a rule's from the end of the row.
const LABEL_GAP: f32 = 5.;
/// Just under five and a half points: the native tree has half a pixel go down here.
const ARROW_LEFT: f32 = 5.45;
const ARROW_GAP: f32 = 2.;
const RULE_END: f32 = 7.;
const LEADING: f32 = 14.;
const STEP: f32 = 8.;
const TRAILING: f32 = 9.;
const GAP: f32 = 2.;
const LINE_END: f32 = 3.;
pub(crate) const ICON: f32 = 16.;
pub(crate) const MARKER: f32 = 16.;

fn inset(depth: usize) -> f32 {
    LEADING + STEP * depth as f32
}
fn text_width(width: f32, depth: usize, marked: bool, scale: f32) -> f32 {
    let start = inset(depth) + ICON + GAP + ICON + LABEL_GAP / scale;
    let end = if marked { GAP + MARKER } else { TRAILING };
    (width - start - end).max(0.)
}

/// Where the words of a row begin, which is where the keyboard opens its menu.
pub(crate) fn words(depth: usize, scale: f32) -> f32 {
    inset(depth) + ICON + GAP + ICON + (LABEL_GAP - 1.) / scale
}

pub(crate) fn separator(width: Pixels, scale: f32, theme: Theme) -> AnyElement {
    div()
        .flex_none()
        .w(width)
        .h(px(HEIGHT))
        // The middle of the line is the middle of the row, or the nearest pixel below it.
        .pt(px(HEIGHT / 2. - 0.45))
        .pl(px(8.))
        .pr(px(RULE_END + 1. / scale))
        .child(div().w_full().h(px(1.)).bg(rgb(theme.tree_rule())))
        .into_any_element()
}

#[derive(Clone, Default)]
pub(crate) struct HitRegion(Rc<Cell<Option<Pixels>>>);
impl HitRegion {
    pub fn disclosure(&self, event: &ClickEvent) -> bool {
        matches!(event, ClickEvent::Mouse(click) if self.arrow(click.down.position.x))
    }

    fn arrow(&self, x: Pixels) -> bool {
        self.0.get().is_some_and(|edge| x < edge)
    }
}

/// The line that shows where between two rows something would go: two pixels high, pointed at
/// both ends, and as wide as the rows' own contents.
pub(crate) fn line(width: Pixels, theme: Theme, window: &Window) -> AnyElement {
    let pixel = selection::hairline(window);
    let ink = rgb(theme.text);
    let bar = |x: Pixels, wide: Pixels, over: f32| {
        div()
            .absolute()
            .left(x)
            .top(pixel * (2. - over))
            .w(wide)
            .h(pixel * (2. + 2. * over))
            .bg(ink)
    };
    let start = px(inset(0) + ICON + GAP);
    let end = width - px(LINE_END);
    div()
        .size_full()
        .relative()
        .child(bar(start, end - start, 0.))
        .child(bar(start, pixel, 2.))
        .child(bar(start + pixel, pixel, 1.))
        .child(bar(end - pixel, pixel, 2.))
        .child(bar(end - pixel * 2., pixel, 1.))
        .into_any_element()
}

/// Where the line's own middle begins in what `line` draws, and how high that is.
pub(crate) const LINE_TOP: f32 = 2.;
pub(crate) const LINE_HEIGHT: f32 = 6.;

/// How a row looks. It changes at once, as in the native tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Look {
    Rest,
    Hovered,
    /// The chosen row while the keyboard and the pointer are elsewhere.
    Chosen,
    /// The chosen row with the keyboard or under the pointer.
    Lifted,
    /// A row that is held or that something is held over.
    Lit,
}

impl Look {
    fn of(chosen: bool, focused: bool, held: Option<bool>, over: bool, pressed: bool) -> Self {
        match (chosen, held) {
            // The row of the folder in view does not light.
            (true, Some(_)) if focused => Self::Lit,
            (true, Some(_)) => Self::Chosen,
            (true, None) if focused || over || pressed => Self::Lifted,
            (true, None) => Self::Chosen,
            (false, Some(true)) => Self::Lit,
            (false, None) if pressed => Self::Lit,
            (false, None) if over => Self::Hovered,
            (false, _) => Self::Rest,
        }
    }

    /// The selection mark it draws: whether it is the lifted one, and whether it is in use.
    fn mark(self) -> Option<(bool, bool)> {
        match self {
            Self::Rest | Self::Hovered => None,
            Self::Chosen => Some((false, false)),
            Self::Lifted => Some((true, true)),
            Self::Lit => Some((false, true)),
        }
    }
}

fn released<E: Render + 'static>(
    key: u64,
    owner: &WeakEntity<E>,
) -> impl Fn(&MouseUpEvent, &mut Window, &mut App) + 'static {
    let owner = owner.clone();
    move |_, _, cx| {
        if motion::set_pressed(cx, key, false) {
            let _ = owner.update(cx, |_, cx| cx.notify());
        }
    }
}

pub(crate) struct Item {
    pub index: usize,
    pub depth: usize,
    pub width: Pixels,
    pub label: SharedString,
    pub glyph: AnyElement,
    pub marker: Option<AnyElement>,
    pub editor: Option<AnyElement>,
    pub selected: bool,
    pub focused: bool,
    /// Something is held over the tree, and whether over this row. No row shows the pointer then.
    pub held: Option<bool>,
    pub expanded: Option<bool>,
    pub key: u64,
}

pub(crate) struct Rendered {
    pub row: Stateful<Div>,
    pub hit: HitRegion,
    pub truncated: bool,
}

impl Item {
    pub fn render<E: Render + 'static>(
        self,
        owner: &WeakEntity<E>,
        window: &Window,
        cx: &App,
    ) -> Rendered {
        let Self {
            index,
            depth,
            width,
            label,
            glyph,
            marker,
            editor,
            selected,
            focused,
            held,
            expanded,
            key,
        } = self;
        let theme = Theme::for_window(window);
        let look = Look::of(
            selected,
            focused,
            held,
            motion::state(cx, key),
            motion::is_pressed(cx, key),
        );
        let paper = match look.mark() {
            Some((lifted, in_use)) => selection::colors(theme, lifted, in_use).0,
            None if look == Look::Hovered => selection::item_hover(theme),
            None => theme.panel,
        };
        let mark = look.mark().and_then(|(lifted, in_use)| {
            selection::marks(true, lifted, in_use, Corners::Point, window)
        });
        let hit = HitRegion::default();
        let scale = window.scale_factor();
        let available = text_width(width.into(), depth, marker.is_some(), scale);
        let ink = if theme.contrast() {
            theme.selection_ink(look.mark().is_some())
        } else {
            theme.text
        };
        let mut text = list_text::label(label.clone(), available, ink, paper);
        let truncated = editor.is_none() && text.truncated(window, cx);
        let side = px(ICON);
        let mut row = div()
            .id(("tree-item", index))
            .role(Role::TreeItem)
            .aria_level(depth)
            .aria_selected(selected)
            .aria_label(label)
            .flex()
            .flex_none()
            .relative()
            .items_center()
            .w(width)
            .h(px(HEIGHT))
            .min_w_0()
            .overflow_hidden()
            .rounded(px(1.))
            .gap(px(GAP))
            .pl(px(inset(depth)))
            .pr(px(if marker.is_some() { 0. } else { TRAILING }))
            .bg(rgb(paper))
            .on_hover(motion::tracker(key, owner.clone()))
            .on_mouse_down(MouseButton::Left, {
                let (owner, hit) = (owner.clone(), hit.clone());
                move |event, _, cx| {
                    // The arrow only opens a branch.
                    let arrow = expanded.is_some() && hit.arrow(event.position.x);
                    if !arrow && motion::set_pressed(cx, key, true) {
                        let _ = owner.update(cx, |_, cx| cx.notify());
                    }
                }
            })
            // A click ends the event for whoever comes after it.
            .capture_any_mouse_up(released(key, owner))
            .on_mouse_up_out(MouseButton::Left, released(key, owner))
            .children(mark.map(|mark| mark.inset_0()));
        if focused {
            row = row.aria_active_descendant();
        }
        let mut gutter = div().size(side).flex_none();
        if let Some(open) = expanded {
            row = row.aria_expanded(open);
            let caret = motion::key("tree-disclosure", key);
            let hot = motion::state(cx, caret);
            let icon = Glyph::Tree {
                expanded: open,
                hot,
            };
            let button = div()
                .id(("disclose", index))
                .size(side)
                .relative()
                .left(px(-ARROW_LEFT - ARROW_GAP / scale))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(3.))
                .on_hover(motion::tracker(caret, owner.clone()))
                .child(icon);
            gutter = gutter.child(button);
        }
        let target = hit.clone();
        let contents = div()
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_center()
            .on_children_prepainted(move |bounds, _, _| {
                target.0.set(bounds.first().map(|b| b.origin.x));
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .size(side)
                    .items_center()
                    .justify_center()
                    .child(glyph),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .ml(px(LABEL_GAP / scale))
                    .truncate()
                    .flex()
                    .items_center()
                    .text_size(px(12.))
                    .text_color(rgb(theme.text))
                    .child(editor.unwrap_or_else(|| text.into_any_element())),
            );
        let row = row
            .child(gutter)
            .child(contents)
            .children(marker.map(|icon| div().flex_none().size(px(MARKER)).child(icon)));
        Rendered {
            row,
            hit,
            truncated,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_row_looks_as_in_file_explorer() {
        let look =
            |chosen, focused, held, over, pressed| Look::of(chosen, focused, held, over, pressed);
        for (held, over, pressed, other, chosen, focused) in [
            (None, false, false, Look::Rest, Look::Chosen, Look::Lifted),
            (None, true, false, Look::Hovered, Look::Lifted, Look::Lifted),
            (None, true, true, Look::Lit, Look::Lifted, Look::Lifted),
            // Something is dragged over this row, and over another.
            (Some(true), true, false, Look::Lit, Look::Chosen, Look::Lit),
            (
                Some(false),
                true,
                false,
                Look::Rest,
                Look::Chosen,
                Look::Lit,
            ),
        ] {
            assert_eq!(look(false, false, held, over, pressed), other);
            assert_eq!(look(true, false, held, over, pressed), chosen);
            assert_eq!(look(true, true, held, over, pressed), focused);
        }
    }

    #[test]
    fn marker_uses_the_end_of_the_row_and_indentation_consumes_caption_space() {
        assert_eq!(text_width(364., 0, true, 2.), 295.5);
        assert_eq!(text_width(364., 2, true, 2.), 279.5);
        assert_eq!(text_width(364., 0, false, 2.), 304.5);
        assert_eq!(text_width(364., 0, true, 1.), 293.);
        assert_eq!(text_width(75., 10, true, 2.), 0.);
    }
}
