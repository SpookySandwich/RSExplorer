//! Resolve commands against the most recent painted layout. Crossing a
//! heading changes the selected range, crossing a property never does.
use super::RSExplorer;
use crate::folder_views::flow::{Target, Travel};

impl RSExplorer {
    pub(super) fn toggle_group(&mut self, index: usize) {
        if index >= self.grouping.groups.len() {
            return;
        }
        self.cancel_click_rename();
        self.item_focus.toggle(
            &mut self.grouping,
            index,
            &mut self.selected,
            &mut self.cursor,
            &mut self.anchor,
        );
        self.rows_revision = self.rows_revision.wrapping_add(1);
        self.reveal = None;
        self.details_scroll.reveal_group(index);
    }

    pub(super) fn focus_group(&mut self, index: usize, ctrl: bool, shift: bool, movement: bool) {
        self.cancel_click_rename();
        self.item_focus.select_group(
            &self.grouping,
            crate::folder_views::flow::GroupSelection {
                index,
                ctrl,
                shift,
                movement,
            },
            &mut self.selected,
            &mut self.cursor,
            &mut self.anchor,
        );
        self.reveal = None;
        if movement {
            self.details_scroll.reveal_group(index);
        }
    }

    pub(super) fn move_cursor(&mut self, direction: Travel, ctrl: bool, shift: bool, scale: f32) {
        let count = if matches!(direction, Travel::Horizontal(_)) {
            self.columns().count()
        } else {
            0
        };
        let Some(step) = self.details_scroll.movement(
            self.item_focus,
            self.cursor,
            direction,
            count,
            crate::selection::Change::select(ctrl, shift, true),
        ) else {
            return;
        };
        self.cancel_click_rename();
        if let Some((index, change)) = step.selection {
            self.change_selection(index, change, true);
        }
        match step.target {
            Target::Item(index) => {
                if !matches!(direction, Travel::Vertical(_)) {
                    self.item_focus.column = 0;
                }
                self.reveal = Some(index);
            }
            Target::Field(column) => {
                let mut focus = self.item_focus;
                focus.field(
                    column,
                    &self.horizontal,
                    self.measured_columns(scale).map(|(_, width)| width),
                );
                self.item_focus = focus;
                self.cursor = self.keyboard_cursor();
                self.reveal = self.cursor;
            }
            Target::Group(index) => self.focus_group(index, ctrl, shift, true),
            Target::Toggle(index) => self.toggle_group(index),
        }
    }
}
