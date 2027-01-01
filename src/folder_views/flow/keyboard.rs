//! The list has one keyboard cursor, which can land on an item, one
//! of its properties, or a heading. Selection and its range anchor are
//! independent. A heading is a stop even when it contains no visible rows.
use super::{Flow, Handle, Travel};
use crate::{folder_views::FolderView, selection::Change};
use gpui::{ScrollHandle, point, px};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Focus {
    pub column: usize,
    pub heading: Option<usize>,
    pub selected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Item(usize),
    Field(usize),
    Group(usize),
    Toggle(usize),
}

/// Pointer presses and keyboard travel use the same selection rules.
/// Ctrl+travel moves only the focus, while Ctrl+press toggles a group.
pub(crate) struct GroupSelection {
    pub index: usize,
    pub ctrl: bool,
    pub shift: bool,
    pub movement: bool,
}

impl Focus {
    /// A collapsed heading can be highlighted without making hidden files
    /// the target of Delete, Cut or other selection commands.
    pub fn select_group(
        &mut self,
        groups: &crate::listing::groups::Grouping,
        action: GroupSelection,
        selected: &mut crate::app::Selected,
        cursor: &mut Option<usize>,
        anchor: &mut Option<usize>,
    ) {
        let GroupSelection {
            index,
            ctrl,
            shift,
            movement,
        } = action;
        let Some(group) = groups.groups.get(index) else {
            return;
        };
        let range = group.items.clone();
        let collapsed = groups.collapsed.contains(&group.label);
        let was_selected = if collapsed {
            self.heading == Some(index) && self.selected
        } else {
            !range.is_empty() && selected.range(range.clone()).count() == range.len()
        };
        let focus_only = ctrl && movement && !shift;
        let take = if focus_only {
            was_selected
        } else {
            !ctrl || shift || !was_selected
        };
        if !focus_only {
            if !ctrl {
                selected.clear();
            }
            if shift && !range.is_empty() {
                let first = *anchor.get_or_insert_with(|| cursor.unwrap_or(range.start));
                selected.extend(
                    (first.min(range.start)..=first.max(range.end - 1))
                        .filter(|&i| !groups.is_hidden(i)),
                );
            } else if !collapsed {
                if take {
                    selected.extend(range.clone());
                } else {
                    selected.retain(|i| !range.contains(i));
                }
                *anchor = Some(range.start);
            } else if !ctrl {
                *anchor = None;
            }
        }
        *cursor = None;
        *self = Self::group(index, collapsed && take);
    }

    pub fn toggle(
        &mut self,
        groups: &mut crate::listing::groups::Grouping,
        index: usize,
        selected: &mut crate::app::Selected,
        cursor: &mut Option<usize>,
        anchor: &mut Option<usize>,
    ) {
        let Some(group) = groups.groups.get(index) else {
            return;
        };
        let range = group.items.clone();
        if groups.collapsed.remove(&group.label) {
            if self.heading == Some(index) && self.selected {
                selected.extend(range);
            }
            *self = Self::group(index, false);
        } else {
            let all = !range.is_empty() && selected.range(range.clone()).count() == range.len();
            groups.collapsed.insert(group.label.clone());
            selected.retain(|i| !range.contains(i));
            if anchor.is_some_and(|i| range.contains(&i)) {
                *anchor = None;
            }
            *self = Self::group(index, all);
        }
        *cursor = None;
    }

    pub fn group(index: usize, selected: bool) -> Self {
        Self {
            heading: Some(index),
            selected,
            column: 0,
        }
    }

    /// `active` is whether the list is being used, and `cues` whether the keyboard shows in it.
    pub fn state(self, index: usize, active: bool, cues: bool) -> crate::group_header::State {
        crate::group_header::State {
            focused: active && cues && self.heading == Some(index),
            selected: self.selected && self.heading == Some(index),
            active,
        }
    }
    pub fn item(&mut self, movement: bool) {
        self.heading = None;
        self.selected = false;
        if !movement {
            self.column = 0;
        }
    }
    pub fn field(
        &mut self,
        column: usize,
        horizontal: &ScrollHandle,
        widths: impl Iterator<Item = f32>,
    ) {
        *self = Self {
            column,
            ..Default::default()
        };
        crate::item_view::panel::reveal_column(horizontal, column, widths);
    }
}

/// A cursor move and the associated selection are one decision, including
/// when navigation lands on a property or stops at an edge.
pub(crate) struct Movement {
    pub target: Target,
    pub selection: Option<(usize, Change)>,
}

impl Handle {
    pub fn movement(
        &self,
        focus: Focus,
        current: Option<usize>,
        direction: Travel,
        columns: usize,
        change: Change,
    ) -> Option<Movement> {
        let state = self.current.borrow();
        let flow = &state.as_ref()?.flow;
        let offset = self.scroll.offset();
        let origin = if flow.list() { offset.x } else { offset.y };
        flow.movement(
            focus,
            current,
            direction,
            columns,
            -f32::from(origin),
            change,
        )
    }

    pub fn reveal_group(&self, index: usize) {
        let state = self.current.borrow();
        let Some(flow) = state.as_ref().map(|s| &s.flow) else {
            return;
        };
        let Some(rect) = flow.sections.get(index).and_then(|s| s.heading) else {
            return;
        };
        let offset = self.scroll.offset();
        let align = |start: f32, end: f32, origin: f32, extent: f32| {
            let origin = if start < origin || end - start >= extent {
                start
            } else {
                (end - extent).max(origin)
            };
            px(-origin.max(0.))
        };
        let point = if flow.list() {
            point(
                align(rect.left, rect.right, -f32::from(offset.x), flow.viewport.0),
                px(0.),
            )
        } else {
            point(
                px(0.),
                align(rect.top, rect.bottom, -f32::from(offset.y), flow.viewport.1),
            )
        };
        self.scroll.set_offset(point);
    }
}

impl Flow {
    fn movement(
        &self,
        focus: Focus,
        current: Option<usize>,
        direction: Travel,
        columns: usize,
        origin: f32,
        change: Change,
    ) -> Option<Movement> {
        // With a single item and no headings, even a key that cannot
        // advance selects that item. With multiple items, a key that
        // simply reveals the same row leaves the selection intact.
        let only = matches!(&*self.sections, [s] if s.heading.is_none() && s.items.len()==1);
        let target = self
            .target(focus, current, direction, columns, origin)
            .or_else(|| only.then_some(Target::Item(0)))?;
        let selection = if only {
            Some((0, Change::Replace))
        } else if let Target::Item(index) = target
            && (focus.heading.is_some() || current.unwrap_or_else(|| self.on_line(0, 0)) != index)
        {
            Some((index, change))
        } else {
            None
        };
        Some(Movement { target, selection })
    }

    fn target(
        &self,
        focus: Focus,
        current: Option<usize>,
        direction: Travel,
        columns: usize,
        origin: f32,
    ) -> Option<Target> {
        let groups = self
            .sections
            .first()
            .is_some_and(|section| section.heading.is_some());
        let adjacent =
            |i: usize, n: isize| i.checked_add_signed(n).filter(|&i| i < self.sections.len());
        let last = |i: usize| {
            let section = &self.sections[i];
            if section.lines == 0 {
                Target::Group(i)
            } else if self.list() {
                Target::Item(section.items.end - 1)
            } else {
                Target::Item(section.items.start + (section.lines - 1) * self.capacity)
            }
        };
        if groups && let Some(i) = focus.heading.filter(|&i| i < self.sections.len()) {
            let section = &self.sections[i];
            match direction {
                Travel::Horizontal(n) if self.list() => return adjacent(i, n).map(Target::Group),
                Travel::Horizontal(n) => {
                    return ((n > 0) == (section.lines == 0)).then_some(Target::Toggle(i));
                }
                Travel::Vertical(n) if n < 0 => return adjacent(i, -1).map(last),
                Travel::Vertical(_) => {
                    return if section.lines > 0 {
                        Some(Target::Item(section.items.start))
                    } else {
                        adjacent(i, 1).map(Target::Group)
                    };
                }
                Travel::Page(n) if n < 0 && i == 0 => return None,
                Travel::Page(n) if n < 0 && section.lines == 0 => return adjacent(i, -1).map(last),
                Travel::Page(n) if n > 0 && section.lines == 0 => {
                    return adjacent(i, 1).map(Target::Group);
                }
                _ => {}
            }
        }
        if let Travel::Horizontal(n) = direction {
            match self.mode {
                FolderView::Details => {
                    let next = focus
                        .column
                        .saturating_add_signed(n)
                        .min(columns.saturating_sub(1));
                    return (columns > 0 && self.line_count > 0 && next != focus.column)
                        .then_some(Target::Field(next));
                }
                FolderView::Content => return None,
                _ => {}
            }
        }
        if groups {
            let current = current.or_else(|| {
                focus
                    .heading
                    .and_then(|i| self.sections.get(i))
                    .map(|s| s.items.start)
            });
            if let Some(item) = current
                && let Some(section) = self.section(item)
            {
                let i = self.sections.partition_point(|s| s.items.end <= item);
                if let Travel::Vertical(n) = direction {
                    let offset = item - section.items.start;
                    let step = if self.list() { 1 } else { self.capacity };
                    if n < 0 && offset < step {
                        return Some(Target::Group(i));
                    }
                    if n > 0 && offset / step + 1 == section.items.len().div_ceil(step) {
                        return adjacent(i, 1).map(Target::Group);
                    }
                }
            }
            if self.line_count == 0 {
                return match direction {
                    Travel::First => Some(Target::Group(0)),
                    Travel::Last => Some(Target::Group(self.sections.len() - 1)),
                    _ => None,
                };
            }
            let item = self.travel_from(current, direction, origin)?;
            if matches!(direction,Travel::Page(n) if n<0) && item == self.on_line(0, 0) {
                return Some(Target::Group(0));
            }
            return Some(Target::Item(item));
        }
        self.travel_from(current, direction, origin)
            .map(Target::Item)
    }
}
