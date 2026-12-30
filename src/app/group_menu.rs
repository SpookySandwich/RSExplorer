//! Grouping commands shared by Sort on the command bar and Group by in the folder.
use super::{Command, RSExplorer, SortColumn, SortSpec};
use crate::locale::{Text, tr};
use gpui::SharedString;

pub(crate) struct Choice {
    pub label: SharedString,
    pub checked: bool,
    pub command: Command,
    pub section: bool,
    pub enabled: bool,
}

impl Choice {
    fn new(label: impl Into<SharedString>, command: Command) -> Self {
        Self {
            label: label.into(),
            command,
            checked: false,
            section: false,
            enabled: true,
        }
    }
}

fn choices(
    columns: impl IntoIterator<Item = (SortColumn, SharedString)>,
    current: Option<SortSpec>,
    context: bool,
) -> Vec<Choice> {
    let columns = columns.into_iter().map(|(column, label)| {
        let active = current.filter(|spec| spec.column == column);
        // Choosing the one it is grouped by turns the groups round.
        let by = SortSpec {
            column,
            descending: active.map_or(column.starts_descending(), |by| !by.descending),
        };
        Choice {
            checked: active.is_some(),
            ..Choice::new(label, Command::GroupBy(Some(by)))
        }
    });
    let descending = current.map(|spec| spec.descending);
    with_directions(columns, descending, Command::GroupBy(None), context)
}

/// `current` is which way the groups go, if there are any.
fn with_directions(
    columns: impl Iterator<Item = Choice>,
    current: Option<bool>,
    none: Command,
    context: bool,
) -> Vec<Choice> {
    let mut items: Vec<_> = columns.collect();
    if current.is_some() {
        items.push(Choice::new(tr(Text::NoGroup), none));
    }
    if context {
        for (label, descending) in [(tr(Text::Ascending), false), (tr(Text::Descending), true)] {
            items.push(Choice {
                checked: current == Some(descending),
                section: !descending,
                enabled: current.is_some(),
                ..Choice::new(label, Command::SetGroupDirection(descending))
            });
        }
    }
    if context {
        items.push(Choice {
            section: true,
            ..Choice::new(tr(Text::MoreMenu), Command::ChooseColumns)
        });
    }
    items
}

impl RSExplorer {
    /// A place groups by its folder's own columns.
    fn page_groups(&self, context: bool, cx: &gpui::App) -> Option<Vec<Choice>> {
        let page = self.page.as_ref()?;
        let group = page.arrangement(cx)?.group;
        let columns = page
            .fields(context, cx)
            .into_iter()
            .map(|(index, label)| Choice {
                checked: group.is_some_and(|by| by.field == index),
                ..Choice::new(label, Command::GroupPageBy(Some(index)))
            });
        let descending = group.map(|by| by.descending);
        let none = Command::GroupPageBy(None);
        Some(with_directions(columns, descending, none, context))
    }

    /// Whether the folder or place in view can be grouped.
    pub(crate) fn can_group(&self, cx: &gpui::App) -> bool {
        self.page
            .as_ref()
            .is_none_or(|page| page.arrangement(cx).is_some())
    }

    pub(crate) fn group_choices(&self, cx: &gpui::App) -> Vec<Choice> {
        if let Some(choices) = self.page_groups(false, cx) {
            return choices;
        }
        choices(self.labelled(self.sort_fields()), self.grouping.by, false)
    }

    /// The Shell's folder menu follows the visible columns, including their order.
    pub(crate) fn context_groups(&self, cx: &gpui::App) -> Vec<Choice> {
        if let Some(choices) = self.page_groups(true, cx) {
            return choices;
        }
        choices(self.labelled(self.columns()), self.grouping.by, true)
    }

    fn labelled(
        &self,
        fields: impl IntoIterator<Item = SortColumn>,
    ) -> Vec<(SortColumn, SharedString)> {
        fields
            .into_iter()
            .map(|field| (field, self.field_label(field)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_grouping_matches_the_header_and_requires_a_field_for_direction() {
        let columns = [SortColumn::Size, SortColumn::Name];
        let choices = |columns: [SortColumn; 2], by, context| {
            super::choices(columns.map(|c| (c, c.label().into())), by, context)
        };
        let items = choices(columns, None, true);
        assert_eq!(
            items
                .iter()
                .map(|item| item.label.as_ref())
                .collect::<Vec<_>>(),
            [
                tr(Text::Size),
                tr(Text::Name),
                tr(Text::Ascending),
                tr(Text::Descending),
                tr(Text::MoreMenu)
            ]
        );
        assert!(items.iter().all(|item| !item.checked));
        assert!(items[2].section && !items[2].enabled && !items[3].enabled);
        assert!(matches!(items[4].command, Command::ChooseColumns) && items[4].section);
        let by = Some(SortSpec {
            column: SortColumn::Name,
            descending: true,
        });
        let grouped = choices(columns, by, true);
        assert!(grouped[1].checked && grouped[4].checked);
        assert!(matches!(grouped[2].command, Command::GroupBy(None)));
        assert!(grouped.iter().all(|item| item.enabled));
        let turned = Some(SortSpec {
            column: SortColumn::Name,
            descending: false,
        });
        assert!(matches!(&grouped[1].command, Command::GroupBy(spec) if *spec == turned));
        let toolbar = choices(columns, by, false);
        assert!(matches!(toolbar[2].command, Command::GroupBy(None)));
        assert_eq!(toolbar.len(), 3);
        assert_eq!(choices(columns, None, false).len(), 2);
    }
}
