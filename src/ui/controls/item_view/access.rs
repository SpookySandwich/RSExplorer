//! UI Automation represents an Explorer file as a list item in every view.
//! A table row or cell would be announced as a DataItem and would lose its
//! SelectionItem pattern. What a view shows of the file are its children: an
//! edit for each property, with the column as its name and the text as its value.
use crate::folder_views::flow::{Body, Cell, Flow};
use crate::locale::{Text, tr, trf};
use accesskit::ActionData;
use gpui::{
    AccessibleAction, AnyElement, App, Bounds, Div, IntoElement, Pixels, Role, SharedString,
    Stateful, StatefulInteractiveElement, Window, point, px, size,
};

type Row = (Bounds<Pixels>, AnyElement);

/// A screen reader must be able to keep the focused item when the user
/// wheels away and reach the next item at either edge of the viewport.
/// Retain only their names, identities and actions. In particular, never
/// ask for a thumbnail or a property to expose an offscreen row.
#[derive(Default)]
pub(crate) struct Edges {
    before: Vec<Row>,
    after: Vec<Row>,
}

impl Edges {
    pub fn for_view(
        flow: &Flow,
        visible: &[Cell],
        cursor: Option<usize>,
        window: &Window,
        build: impl Fn(usize) -> Stateful<Div>,
    ) -> Self {
        let mut indices = visible.iter().filter_map(|cell| match cell.body {
            Body::File { index } => Some(index),
            Body::Heading(_) => None,
        });
        let first = indices.next().unwrap_or(usize::MAX);
        let last = indices.next_back().unwrap_or(first);
        Self::for_range(
            first..last.saturating_add(1),
            cursor,
            window,
            |index| {
                let rect = flow.item_box(index)?;
                Some(Bounds::new(
                    point(px(rect.left), px(rect.top)),
                    size(px(rect.right - rect.left), px(rect.bottom - rect.top)),
                ))
            },
            build,
        )
    }

    pub(crate) fn for_range(
        visible: std::ops::Range<usize>,
        cursor: Option<usize>,
        window: &Window,
        bounds: impl Fn(usize) -> Option<Bounds<Pixels>>,
        build: impl Fn(usize) -> Stateful<Div>,
    ) -> Self {
        let mut rows = Self::default();
        if !window.is_a11y_active() {
            return rows;
        }
        let previous = visible.start.checked_sub(1);
        let next = (visible.end != usize::MAX).then_some(visible.end);
        let focused = cursor.filter(|index| Some(*index) != previous && Some(*index) != next);
        for index in [focused, previous, next].into_iter().flatten() {
            if visible.contains(&index) {
                continue;
            }
            let Some(bounds) = bounds(index) else {
                continue;
            };
            let row = (
                bounds,
                focus(build(index), cursor == Some(index)).into_any_element(),
            );
            if index < visible.start {
                rows.before.push(row)
            } else {
                rows.after.push(row)
            }
        }
        rows
    }

    pub fn around(self, visible: impl Iterator<Item = Row>) -> Vec<Row> {
        if self.before.is_empty() && self.after.is_empty() {
            return visible.collect();
        }
        self.before
            .into_iter()
            .chain(visible)
            .chain(self.after.into_iter().rev())
            .collect()
    }
}

pub(crate) fn list(host: Stateful<Div>, label: &'static str, count: usize) -> Stateful<Div> {
    grid(host, label, (count, 0), || None)
}

/// A list whose items are in rows and columns. How many there are is asked
/// once the list has been laid out.
pub(crate) fn grid(
    host: Stateful<Div>,
    label: &'static str,
    (count, selected): (usize, usize),
    extent: impl FnOnce() -> Option<(usize, usize)> + 'static,
) -> Stateful<Div> {
    host.role(Role::ListBox)
        .aria_label(label)
        .aria_size_of_set(count)
        .a11y_synthetic_children(move |tree| {
            let node = tree.parent_node();
            node.set_multiselectable();
            node.set_state_description(crate::view::counted_aloud(count, selected));
            if let Some((rows, columns)) = extent() {
                node.set_row_count(rows);
                node.set_column_count(columns);
            }
        })
}

/// A property of an item as a screen reader hears of it.
#[derive(Clone)]
pub(crate) struct Property {
    /// What its column is called.
    label: SharedString,
    /// The same in every language.
    id: SharedString,
    at: Option<(usize, usize)>,
    compact: bool,
    scale: f32,
    /// What an icon takes of the front of a cell.
    lead: f32,
}

impl Property {
    /// Nothing as long as nobody listens.
    pub fn new(
        label: impl Into<SharedString>,
        id: impl Into<SharedString>,
        window: &Window,
    ) -> Option<Self> {
        window.is_a11y_active().then(|| Self {
            label: label.into(),
            id: id.into(),
            at: None,
            compact: false,
            scale: window.scale_factor(),
            lead: 0.,
        })
    }

    pub fn name(window: &Window) -> Option<Self> {
        Self::new(tr(Text::Name), "System.ItemNameDisplay", window)
    }

    /// Its cell begins with an icon, and the text so much further on.
    pub fn behind_icon(mut self, lead: f32) -> Self {
        self.lead = lead;
        self
    }

    /// The same property in a table, where it has a row and a column.
    pub fn at(mut self, row: usize, column: usize, compact: bool) -> Self {
        self.at = Some((row, column));
        self.compact = compact;
        self
    }
}

/// Moves the sides of what accessibility tools are told of an element inwards.
fn shrink(node: &mut gpui::accesskit::Node, edges: gpui::Edges<f32>, scale: f32) {
    if let Some(mut bounds) = node.bounds() {
        bounds.x0 += f64::from(edges.left * scale);
        bounds.y0 += f64::from(edges.top * scale);
        bounds.x1 -= f64::from(edges.right * scale);
        bounds.y1 -= f64::from(edges.bottom * scale);
        node.set_bounds(bounds);
    }
}

pub(crate) fn property(
    cell: Stateful<Div>,
    property: Option<Property>,
    value: &SharedString,
) -> Stateful<Div> {
    let Some(Property {
        label,
        id,
        at,
        compact,
        scale,
        lead,
    }) = property
    else {
        return cell;
    };
    let cell = cell
        .role(Role::TextInput)
        .aria_label(label)
        .aria_value(value.clone())
        .accessibility_id(id)
        .a11y_synthetic_children(move |tree| {
            let node = tree.parent_node();
            node.set_read_only();
            if at.is_some() {
                // Explorer tells of the line of text, from the edge of the column on. In compact
                // view that is all of the row's mark.
                let (top, bottom) = if compact { (0., -3.) } else { (5., 2.) };
                let edges = gpui::Edges {
                    top,
                    right: 1.,
                    bottom,
                    left: lead - 1.,
                };
                shrink(node, edges, scale);
            }
        });
    match at {
        Some((row, column)) => cell.aria_row_index(row).aria_column_index(column),
        None => cell,
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Request {
    Open,
    Focus,
    /// This one and nothing else.
    Only,
    Select(bool),
    Reveal,
}

impl Request {
    /// Selecting twice before a repaint is idempotent. Focus moves the
    /// keyboard cursor independently of a multiple selection.
    pub fn change(self, selected: bool) -> Option<crate::selection::Change> {
        use crate::selection::Change;
        match self {
            Self::Reveal => None,
            Self::Select(on) if on != selected => Some(Change::Toggle),
            Self::Only => Some(Change::Replace),
            Self::Open if !selected => Some(Change::Replace),
            _ => Some(Change::Focus),
        }
    }
}

/// Exactly one descendant of the focused list owns UIA focus. A Details
/// property can own it while the surrounding file retains selection.
pub(crate) fn focus(target: Stateful<Div>, active: bool) -> Stateful<Div> {
    if active {
        target.aria_active_descendant()
    } else {
        target
    }
}

/// An item among all those of its list.
pub(crate) struct Entry {
    pub index: usize,
    pub count: usize,
    pub name: SharedString,
    pub selected: bool,
    /// How much of each side has nothing drawn on it.
    pub blank: gpui::Edges<f32>,
}

pub(crate) fn item(
    row: Stateful<Div>,
    entry: Entry,
    window: &Window,
    send: impl Fn(Request, &mut Window, &mut App) + Clone + 'static,
) -> Stateful<Div> {
    let Entry {
        index,
        count,
        name,
        selected,
        blank,
    } = entry;
    let row = row
        .role(Role::ListItem)
        .aria_label(name.clone())
        .aria_selected(selected);
    if !window.is_a11y_active() {
        return row;
    }
    let position = trf(Text::ItemOf, &[&(index + 1), &count]);
    let scale = window.scale_factor();
    // AccessKit forwards a change of SelectionItem.IsSelected as Click.
    // Its default click emulation would hit the centre of a possibly
    // clipped cell, and could start a rename instead of deselecting it.
    let select = send.clone();
    let focus = send.clone();
    let open = send.clone();
    row.aria_position_in_set(index)
        .aria_value(name)
        .a11y_synthetic_children(move |tree| {
            let node = tree.parent_node();
            node.set_state_description(position);
            shrink(node, blank, scale);
        })
        .on_a11y_action(AccessibleAction::CustomAction, move |data, window, cx| {
            // The two things a click does not do. See vendor/accesskit_windows.
            let request = match data {
                Some(ActionData::CustomAction(1)) => Request::Only,
                _ => Request::Open,
            };
            open(request, window, cx);
        })
        .on_a11y_action(AccessibleAction::Click, move |_, window, cx| {
            select(Request::Select(!selected), window, cx);
        })
        .on_a11y_action(AccessibleAction::Focus, move |_, window, cx| {
            focus(Request::Focus, window, cx);
        })
        .on_a11y_action(AccessibleAction::ScrollIntoView, move |_, window, cx| {
            send(Request::Reveal, window, cx);
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selection::Change;
    #[test]
    fn selection_requests_never_toggle_twice() {
        for selected in [true, false] {
            assert_eq!(
                Request::Select(selected).change(selected),
                Some(Change::Focus)
            );
            assert_eq!(
                Request::Select(!selected).change(selected),
                Some(Change::Toggle)
            );
            assert_eq!(Request::Focus.change(selected), Some(Change::Focus));
            assert_eq!(Request::Reveal.change(selected), None);
            assert_eq!(
                Request::Open.change(selected),
                Some(if selected {
                    Change::Focus
                } else {
                    Change::Replace
                })
            );
            assert_eq!(Request::Only.change(selected), Some(Change::Replace));
        }
    }
}
