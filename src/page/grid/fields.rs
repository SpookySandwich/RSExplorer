//! A place that is a folder of the Shell has the columns its folder gives it, sorts and groups
//! by them, and opens the way File Explorer last left it.
use super::{FilterRow, Layout, Table};
use crate::{
    app::Command,
    column_chooser,
    folder_views::FolderView,
    listing::{
        NaturalName, SortColumn, SortSpec,
        groups::{self, Group, Value},
    },
    page::{Page, items::Items},
    search::{self, Date},
    shell::{
        columns::{self, Value as Cell},
        folder, view_settings,
    },
};
use gpui::{App, AppContext, Context, Entity, SharedString, Window};
use std::{collections::BTreeMap, path::Path, sync::Arc, time::SystemTime};

#[derive(Clone, Debug)]
pub(crate) struct Field {
    pub label: SharedString,
    pub characters: u16,
    pub right: bool,
    pub shown: bool,
    /// In the menus. The others are only among the details to choose from.
    pub offered: bool,
    /// The same column in an ordinary folder.
    pub known: Option<SortColumn>,
    pub name: Option<Box<str>>,
}

impl From<&columns::Column> for Field {
    fn from(column: &columns::Column) -> Self {
        Self {
            label: column.label.clone().into(),
            characters: column.characters,
            right: column.right,
            shown: column.shown,
            offered: column.offered,
            known: column.name.as_deref().and_then(SortColumn::named),
            name: column.name.as_deref().map(Into::into),
        }
    }
}

impl Field {
    /// What this column says of a row, as a heading or a filter has it.
    pub fn value(&self, cell: Option<&Cell>, today: Option<&Date>) -> Value {
        let number = || cell.and_then(|cell| cell.number);
        match self.known {
            Some(known) if known.is_date() => {
                Value::date(number().and_then(folder::time_from_ticks), today)
            }
            Some(SortColumn::Size) => Value::size(number()),
            _ => Value::text(cell.map_or("", |cell| &cell.text)),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct By {
    pub field: usize,
    pub descending: bool,
}

impl By {
    fn up(field: usize) -> Self {
        Self {
            field,
            descending: false,
        }
    }
}

/// How a place opens if File Explorer has not kept anything about it.
#[derive(Clone, Copy)]
pub(crate) struct Usual {
    pub mode: FolderView,
    pub sort: usize,
    pub group: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Arrangement {
    pub fields: Arc<[Field]>,
    pub sort: By,
    /// Nobody has sorted since the groups were taken away: by name, with no arrow over it.
    pub unsorted: bool,
    pub group: Option<By>,
}

/// Read on a worker together with the rows, so that nothing is drawn one way and then another.
#[derive(Clone)]
pub(crate) struct Opening {
    mode: FolderView,
    arrangement: Arrangement,
    /// The columns File Explorer kept, in its order, with their widths.
    columns: Vec<(usize, u32)>,
}

impl Opening {
    pub fn read(place: &Path, columns: &[columns::Column], usual: Usual) -> Self {
        let kept = view_settings::saved(place, None);
        Self::new(columns.iter().map(Field::from).collect(), kept, usual)
    }

    fn new(fields: Arc<[Field]>, kept: Option<view_settings::Saved>, usual: Usual) -> Self {
        let known = kept.as_ref().is_some_and(|kept| kept.mode.is_some());
        let kept = kept.unwrap_or_default();
        // Two columns can be the same one in an ordinary folder. The name decides first.
        let find = |name: &str| {
            let exact = |name: &str| {
                let named = |field: &Field| field.name.as_deref() == Some(name);
                fields.iter().position(named)
            };
            let same = SortColumn::named(name);
            // Explorer's Status is what it draws. The state behind it is another column.
            let drawn = (same == Some(SortColumn::Status))
                .then(|| exact("System.StorageProviderUIStatus"))
                .flatten();
            drawn.or_else(|| exact(name)).or_else(|| {
                fields
                    .iter()
                    .position(|f| same.is_some() && f.known == same)
            })
        };
        let by = |(name, descending): (String, bool)| {
            Some(By {
                field: find(&name)?,
                descending,
            })
        };
        Self {
            mode: kept.mode.map_or(usual.mode, FolderView::from),
            columns: kept
                .columns
                .iter()
                .filter_map(|column| Some((find(&column.name)?, column.width)))
                .collect(),
            arrangement: Arrangement {
                unsorted: false,
                sort: kept.sort.and_then(by).unwrap_or(By::up(usual.sort)),
                group: if known {
                    kept.group.and_then(by)
                } else {
                    usual.group.map(By::up)
                },
                fields,
            },
        }
    }

    /// The columns something has to be read for before the first rows are drawn.
    pub fn needed(&self) -> impl Iterator<Item = usize> + '_ {
        let Arrangement {
            fields,
            sort,
            group,
            ..
        } = &self.arrangement;
        let kept = &self.columns;
        (0..fields.len()).filter(move |&index| {
            sort.field == index
                || group.is_some_and(|by| by.field == index)
                || if kept.is_empty() {
                    fields[index].shown
                } else {
                    kept.iter().any(|&(field, _)| field == index)
                }
        })
    }

    pub fn fields(&self) -> &Arc<[Field]> {
        &self.arrangement.fields
    }
}

/// A row that has a value for each column of its folder.
pub(crate) trait Row: FilterRow + Sized {
    /// Where it stands by name. Things of one kind can come before those of another.
    fn rank(&self) -> (u8, NaturalName);
    fn cell(&self, field: usize) -> Option<&Cell>;
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Nothing,
    Number(u64),
    Text(NaturalName),
}

impl Arrangement {
    pub fn position(&self, name: &str) -> Option<usize> {
        self.fields
            .iter()
            .position(|field| field.name.as_deref() == Some(name))
    }

    /// The rest of the window knows only whether it is sorted, and which way.
    pub fn descriptor(&self) -> SortSpec {
        SortSpec {
            column: self
                .fields
                .get(self.sort.field)
                .and_then(|field| field.known)
                .unwrap_or_default(),
            descending: self.sort.descending,
        }
    }

    /// What a command of the Sort and Group by menus makes of it. Choosing the column it goes
    /// by already turns it round.
    pub fn after(&self, command: &Command) -> Option<Self> {
        let choose = |old: Option<By>, field: usize| {
            let known = self.fields.get(field)?.known;
            Some(By {
                field,
                descending: match old.filter(|by| by.field == field) {
                    Some(by) => !by.descending,
                    None => known.is_some_and(SortColumn::starts_descending),
                },
            })
        };
        let sorted = (!self.unsorted).then_some(self.sort);
        let mut next = self.clone();
        match *command {
            Command::SetPageSort(field) => next.sort = choose(sorted, field)?,
            Command::Sort(column) | Command::SetSortColumn(column) => {
                let field = self.fields.iter().position(|f| f.known == Some(column))?;
                next.sort = choose(sorted, field)?;
            }
            Command::SetSortDirection(descending) => next.sort.descending = descending,
            Command::GroupPageBy(None) => {
                next.group = None;
                next.sort = By::default();
            }
            // What the items are put into groups by is what they are sorted by from then on.
            Command::GroupPageBy(Some(field)) => {
                next.sort = choose(self.group, field)?;
                next.group = Some(next.sort);
            }
            Command::SetGroupDirection(descending) => {
                let group = next.group.as_mut()?;
                group.descending = descending;
                if next.sort.field == group.field {
                    next.sort = *group;
                }
            }
            _ => return None,
        }
        next.unsorted = matches!(command, Command::GroupPageBy(None));
        if let Some(group) = next.group.as_mut().filter(|by| by.field == next.sort.field) {
            *group = next.sort;
        }
        Some(next)
    }

    fn key<R: Row>(&self, row: &R) -> Key {
        // The name decides between rows that have nothing here, and in the first column.
        if self.sort.field == 0 {
            return Key::Nothing;
        }
        match row.cell(self.sort.field) {
            Some(Cell {
                number: Some(number),
                ..
            }) => Key::Number(*number),
            Some(cell) if !cell.text.is_empty() => Key::Text(NaturalName::new(&cell.text)),
            _ => Key::Nothing,
        }
    }

    pub fn arrange<R: Row>(&self, rows: Vec<R>) -> (Vec<R>, Arc<[Group]>) {
        let turn = |turned: bool, order: std::cmp::Ordering| {
            if turned { order.reverse() } else { order }
        };
        let descending = self.sort.descending;
        // Names that tie on a column of the folder's own stay in order.
        let names = descending
            && self
                .fields
                .get(self.sort.field)
                .is_none_or(|f| matches!(f.known, Some(SortColumn::Name | SortColumn::Kind)));
        let mut keyed: Vec<_> = rows
            .into_iter()
            .map(|row| (self.key(&row), row.rank(), row))
            .collect();
        keyed.sort_by(|a, b| {
            turn(descending, a.0.cmp(&b.0)).then_with(|| turn(names, a.1.cmp(&b.1)))
        });
        let rows = keyed.into_iter().map(|(_, _, row)| row);
        let Some(by) = self.group else {
            return (rows.collect(), Arc::default());
        };
        let today = search::local_date(SystemTime::now());
        let mut parts = BTreeMap::<Value, Vec<R>>::new();
        for row in rows {
            let value = row.value_for_filter(by.field, today.as_ref());
            parts.entry(value).or_default().push(row);
        }
        let parts = groups::in_order(parts, Value::is_missing, by.descending);
        let mut ordered = Vec::new();
        let mut groups = Vec::with_capacity(parts.len());
        for (value, rows) in parts {
            let start = ordered.len();
            ordered.extend(rows);
            groups.push(Group {
                label: value.label(),
                items: start..ordered.len(),
            });
        }
        (ordered, groups.into())
    }
}

impl Items {
    /// Shows a place the way it was left, unless the user has been here and changed it since.
    pub(crate) fn open_as(&mut self, opening: Opening) {
        self.unopened = false;
        if self.arrangement.is_some() {
            return;
        }
        self.mode = opening.mode;
        self.grid
            .layout
            .adopt(&opening.columns, opening.arrangement.fields.len());
        self.set_arrangement(opening.arrangement);
    }

    pub(crate) fn set_arrangement(&mut self, arrangement: Arrangement) {
        self.unopened = false;
        self.sort = Some(arrangement.descriptor());
        self.arrangement = Some(arrangement);
    }

    pub(crate) fn field(&self, index: usize) -> Option<&Field> {
        self.arrangement.as_ref()?.fields.get(index)
    }

    /// Whether the Sort and Group by menus of a place can do this.
    pub(crate) fn can_arrange(&self, command: &Command) -> bool {
        self.arrangement
            .as_ref()
            .is_some_and(|current| current.after(command).is_some())
    }
}

/// Runs a command of the Sort and Group by menus.
pub(crate) fn rearrange<P: Table>(
    page: &mut P,
    command: &Command,
    window: &mut Window,
    cx: &mut Context<P>,
) -> bool {
    let items = page.items_mut();
    let Some(next) = items
        .arrangement
        .as_ref()
        .and_then(|now| now.after(command))
    else {
        return false;
    };
    if items.arrangement.as_ref().and_then(|now| now.group) != next.group {
        items.grid.groups.collapsed.clear();
        items.selection.focus = Default::default();
    }
    items.selection.focus.column = 0;
    items.set_arrangement(next);
    page.arranged(cx);
    let items = page.items_mut();
    items.reset_input();
    items.focus.focus(window, cx);
    page.items().start_over();
    cx.notify();
    true
}

impl Layout {
    /// Takes the columns a view was kept with. The rest stay to be chosen.
    fn adopt(&mut self, kept: &[(usize, u32)], count: usize) {
        if kept.is_empty() {
            return;
        }
        self.0.clear();
        for &(key, width) in kept {
            if self.0.iter().any(|slot| slot.key == key) {
                continue;
            }
            // Only the first column gives up room to the margin of the pane.
            let margin = if self.0.is_empty() {
                super::panel::PADDING
            } else {
                0.
            };
            let width = width as f32;
            let usable = (48. ..=super::column_header::MAX_WIDTH).contains(&width);
            self.0.push(super::Field {
                key,
                width: width - margin,
                hidden: false,
                resized: usable,
            });
        }
        for key in 0..count {
            if !self.0.iter().any(|slot| slot.key == key) {
                self.0.push(super::Field {
                    key,
                    width: 0.,
                    hidden: true,
                    resized: false,
                });
            }
        }
    }
}

/// Explorer's dialog with every column a place has.
fn choose<P: Table>(view: &Entity<P>, window: &Window, cx: &mut App) {
    let Some(owner) = crate::owner_hwnd(window) else {
        return;
    };
    let scale = window.scale_factor();
    let page = view.read(cx);
    let items = page.items();
    let Some(arrangement) = &items.arrangement else {
        return;
    };
    let defaults = page.widths(scale);
    let width = |key: usize, width: f32| {
        let usual = defaults.get(key).copied().unwrap_or(width);
        ((if width > 0. { width } else { usual }) * scale).round() as u32
    };
    let mut rows: Vec<_> = items
        .grid
        .layout
        .0
        .iter()
        .filter_map(|slot| {
            let label = arrangement.fields.get(slot.key)?.label.to_string();
            (!label.is_empty()).then(|| column_chooser::Column {
                key: slot.key,
                label,
                visible: !slot.hidden,
                required: slot.key == 0,
                pixels: if slot.hidden {
                    0
                } else {
                    width(slot.key, slot.width)
                },
            })
        })
        .collect();
    // Those that are shown come first, in their order. The rest are by name.
    let shown = rows.iter().filter(|row| row.visible).count();
    rows.sort_by_key(|row| !row.visible);
    rows[shown..].sort_by(|a, b| column_chooser::by_label(&a.label, &b.label));
    let before: BTreeMap<_, _> = rows.iter().map(|row| (row.key, row.pixels)).collect();
    let result = cx.background_spawn(async move { column_chooser::show(owner, rows) });
    let view = view.downgrade();
    cx.spawn(async move |cx| {
        let Ok(Some(rows)) = result.await else {
            return;
        };
        let _ = view.update(cx, |page, cx| {
            let layout = &mut page.items_mut().grid.layout;
            let mut slots = Vec::with_capacity(layout.0.len());
            for row in rows {
                let Some(at) = layout.0.iter().position(|slot| slot.key == row.key) else {
                    continue;
                };
                let mut slot = layout.0.remove(at);
                slot.hidden = !row.visible && row.key != 0;
                if row.pixels > 0 && before.get(&row.key) != Some(&row.pixels) {
                    let least = super::column_header::width(10, scale);
                    slot.width = (row.pixels as f32 / scale).max(least);
                    slot.resized = true;
                }
                slots.push(slot);
            }
            slots.append(&mut layout.0);
            layout.0 = slots;
            page.items_mut().selection.focus.column = 0;
            page.fields_changed(cx);
            cx.notify();
        });
    })
    .detach();
}

impl Page {
    pub(crate) fn choose_columns(&self, window: &Window, cx: &mut App) {
        match self {
            Self::ThisPc(page) => choose(page, window, cx),
            Self::Network(page) | Self::Linux(page) => choose(page, window, cx),
            Self::RecycleBin(page) => choose(page, window, cx),
            Self::Home(_) | Self::Gallery(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::view_settings::{Mode, Saved, SavedColumn};

    fn fields() -> Arc<[Field]> {
        [
            ("Name", "System.ItemNameDisplay", true),
            ("Type", "System.ItemTypeText", true),
            ("Total Size", "System.Capacity", true),
            ("Date Deleted", "System.Recycle.DateDeleted", false),
        ]
        .map(|(label, name, shown)| Field {
            label: label.into(),
            characters: 20,
            right: false,
            shown,
            offered: true,
            known: SortColumn::named(name),
            name: Some(name.into()),
        })
        .into()
    }

    const USUAL: Usual = Usual {
        mode: FolderView::Tiles,
        sort: 0,
        group: Some(1),
    };

    #[derive(Clone, Debug, PartialEq)]
    struct Thing(&'static str, &'static str, Option<u64>, [Cell; 2]);
    fn thing(name: &'static str, kind: &'static str, size: Option<u64>) -> Thing {
        let text = |text: &str, number| Cell {
            text: text.into(),
            number,
        };
        let shown = size.map(|size| format!("{size} GB")).unwrap_or_default();
        Thing(name, kind, size, [text(kind, None), text(&shown, size)])
    }
    impl FilterRow for Thing {
        fn value_for_filter(&self, field: usize, _: Option<&Date>) -> Value {
            if field == 0 {
                Value::name(self.0)
            } else {
                Value::text(self.1)
            }
        }
    }
    impl Row for Thing {
        fn rank(&self) -> (u8, NaturalName) {
            (0, NaturalName::new(self.0))
        }
        fn cell(&self, field: usize) -> Option<&Cell> {
            self.3.get(field.checked_sub(1)?)
        }
    }

    fn names(arrangement: &Arrangement) -> (Vec<&'static str>, Vec<(String, usize)>) {
        let rows = vec![
            thing("b", "Disk", Some(9)),
            thing("phone", "Phone", None),
            thing("a", "Disk", Some(10)),
        ];
        let (rows, groups) = arrangement.arrange(rows);
        (
            rows.iter().map(|row| row.0).collect(),
            groups
                .iter()
                .map(|g| (g.label.to_string(), g.items.len()))
                .collect(),
        )
    }

    #[test]
    fn numbers_sort_as_numbers_and_a_second_choice_turns_them_round() {
        let opening = Opening::new(fields(), None, USUAL);
        let first = opening.arrangement;
        assert_eq!(first.group, Some(By::up(1)));
        let (rows, groups) = names(&first);
        assert_eq!(rows, ["a", "b", "phone"]);
        assert_eq!(groups, [("Disk".into(), 2), ("Phone".into(), 1)]);
        let flat = first.after(&Command::GroupPageBy(None)).unwrap();
        let sized = flat.after(&Command::SetPageSort(2)).unwrap();
        assert_eq!(names(&sized).0, ["phone", "b", "a"]);
        let turned = sized.after(&Command::SetPageSort(2)).unwrap();
        assert!(turned.sort.descending);
        assert_eq!(names(&turned).0, ["a", "b", "phone"]);
        assert!(flat.after(&Command::SetGroupDirection(true)).is_none());
        assert!(flat.after(&Command::SetPageSort(9)).is_none());
        let groups = first.after(&Command::GroupPageBy(Some(1))).unwrap();
        // Sorted by it too, and so the names under it go the other way as well.
        assert_eq!(groups.sort, groups.group.unwrap());
        assert_eq!(names(&groups).0, ["phone", "b", "a"]);
        let sorted = groups.after(&Command::SetPageSort(2)).unwrap();
        assert_eq!(sorted.group, groups.group);
        let back = groups.after(&Command::SetSortDirection(false)).unwrap();
        assert_eq!(back.group, Some(By::up(1)));
        let none = groups.after(&Command::GroupPageBy(None)).unwrap();
        assert!(none.unsorted && none.sort == By::up(0));
        let named = none.after(&Command::SetPageSort(0)).unwrap();
        assert!(!named.unsorted && !named.sort.descending);
    }

    #[test]
    fn widths_of_a_folder_leave_room_for_the_margin() {
        // The Recycle Bin's own six.
        let widths = super::super::widths([30, 30, 20, 10, 15, 18].into_iter(), 2.);
        assert_eq!(widths, [265., 270., 180., 90., 135., 162.]);
    }

    #[test]
    fn a_place_opens_as_it_was_left() {
        let kept = |group: Option<&str>| Saved {
            mode: Some(Mode::Details),
            columns: vec![
                SavedColumn {
                    name: "System.ItemNameDisplay".into(),
                    width: 306,
                },
                SavedColumn {
                    name: "System.Capacity".into(),
                    width: 90,
                },
                SavedColumn {
                    name: "System.Unknown".into(),
                    width: 90,
                },
            ],
            sort: Some(("System.Capacity".into(), true)),
            group: group.map(|name| (name.into(), false)),
        };
        // Nothing to group by was chosen too. It is not the same as nothing being kept.
        let opening = Opening::new(fields(), Some(kept(None)), USUAL);
        assert_eq!(opening.mode, FolderView::Details);
        assert_eq!(opening.arrangement.group, None);
        assert_eq!(opening.arrangement.sort.field, 2);
        assert_eq!(opening.needed().collect::<Vec<_>>(), [0, 2]);
        let mut layout = Layout::default();
        layout.adopt(&opening.columns, 4);
        assert_eq!(
            layout.columns().collect::<Vec<_>>(),
            [(0, 306. - super::super::panel::PADDING), (2, 90.)]
        );
        let grouped = Opening::new(fields(), Some(kept(Some("System.ItemTypeText"))), USUAL);
        assert_eq!(grouped.arrangement.group, Some(By::up(1)));
        let usual = Opening::new(fields(), None, USUAL);
        assert_eq!(usual.needed().collect::<Vec<_>>(), [0, 1, 2]);
    }
}
