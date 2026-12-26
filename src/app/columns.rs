//! One model for the order and contents of the header and every visible row.
//! Optional properties are read only for visible rows, unless an explicit
//! sizing, filter, sort or grouping operation needs the whole column.
use super::{Entry, RSExplorer, on_worker, work::Job};
use crate::shell::windows_error;
use crate::{
    details::{format_date, format_kilobytes, format_size, provider_status},
    listing::{
        SortColumn as Field,
        groups::{Property, RowProperties},
    },
    prefs::folders,
};
use gpui::{App, Context, SharedString, Window};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, atomic::Ordering},
};
use windows::Win32::Foundation::ERROR_PROCESS_ABORTED;

mod content;
use crate::item_view::ContentField;
use crate::shell::properties::Layout;

const MAX_CELLS: usize = 2048;
type Key = (usize, Field);

struct Cache<K, V> {
    data: HashMap<K, V>,
    order: VecDeque<K>,
}
impl<K, V> Default for Cache<K, V> {
    fn default() -> Self {
        Self {
            data: HashMap::new(),
            order: VecDeque::new(),
        }
    }
}
impl<K: Copy + Eq + std::hash::Hash, V> Cache<K, V> {
    fn insert(&mut self, key: K, value: V, limit: usize) {
        if self.data.insert(key, value).is_none() {
            self.order.push_back(key);
        }
        while self.order.len() > limit {
            if let Some(old) = self.order.pop_front() {
                self.data.remove(&old);
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Cells {
    /// Counts the tiles that turned out to have fewer properties than there was room for.
    short: u64,
    columns: Cache<Key, SharedString>,
    content: Cache<(usize, Layout), Vec<ContentField>>,
    loading: Job,
    sizing: Job,
}

/// What the folder itself offers, as Explorer does: which properties, and what it calls them.
fn details(folder: &std::path::Path) -> Vec<(Field, String)> {
    let Ok(_apartment) = crate::shell::Apartment::ole() else {
        return Vec::new();
    };
    let bound = crate::shell::folder::bind(folder.as_os_str(), "the folder's details");
    let mut found = Vec::new();
    for column in bound.iter().flat_map(crate::shell::columns::all) {
        let field = column.name.as_deref().and_then(Field::detail);
        if let Some(field) = field.filter(|_| !column.label.is_empty())
            && !found.iter().any(|(known, _)| *known == field)
        {
            found.push((field, column.label));
        }
    }
    found
}

fn choose(
    owner: isize,
    folder: &std::path::Path,
    mut columns: folders::Columns,
    status: bool,
    search: bool,
    scale: f32,
) -> Result<Option<folders::Columns>, String> {
    use crate::column_chooser;
    let mut extra = details(folder);
    // Those that are shown come first, in their order. The rest are by name.
    let mut choices: Vec<(Field, String)> = columns
        .iter(status, search)
        .filter(|&field| columns.shows(field, status, search))
        .map(|field| {
            let own = extra.iter().position(|(known, _)| *known == field);
            let label = own.map(|at| extra.remove(at).1);
            (field, label.unwrap_or_else(|| field.label().to_owned()))
        })
        .collect();
    extra.sort_by(|(_, a), (_, b)| column_chooser::by_label(a, b));
    choices.extend(extra);
    let pixels = |c: &folders::Columns, f| {
        if c.shows(f, status, search) {
            (c.measured_width(f, scale) * scale).round() as u32
        } else {
            0
        }
    };
    let rows = choices
        .iter()
        .enumerate()
        .map(|(key, (field, label))| column_chooser::Column {
            key,
            label: label.clone(),
            required: *field == Field::Name,
            visible: columns.shows(*field, status, search),
            pixels: pixels(&columns, *field),
        })
        .collect();
    let Some(rows) = column_chooser::show(owner, rows)? else {
        return Ok(None);
    };
    let mut order = Vec::new();
    for row in rows {
        let field = choices[row.key].0;
        let before = pixels(&columns, field);
        if row.visible != columns.shows(field, status, search) {
            columns.show(field, row.visible);
        }
        if row.pixels != before && row.pixels > 0 {
            let least = crate::column_header::width(10, scale);
            columns.resize(field, (row.pixels as f32 / scale).max(least));
        }
        if row.visible {
            order.push(field);
        }
    }
    columns.order_visible(&order, status, search);
    Ok(Some(columns))
}

fn inline_label(entry: &Entry, field: Field, extensions: bool, found: bool) -> String {
    if let Some(value) = entry.cell(field) {
        return value.text.to_string();
    }
    match field {
        Field::Name => entry.display_name(extensions).into_owned(),
        Field::Kind => entry.kind.to_string(),
        Field::Modified => entry.modified.and_then(format_date).unwrap_or_default(),
        // What a search finds counts in kilobytes, and so does a compressed folder.
        Field::Size if found || entry.archive().is_some() => {
            entry.size.map(format_kilobytes).unwrap_or_default()
        }
        Field::Size => entry.size.map(format_size).unwrap_or_default(),
        Field::Folder if entry.archive().is_some() => String::new(),
        Field::Status => entry
            .sync_state()
            .and_then(provider_status)
            .map_or("", |(_, s)| s)
            .to_owned(),
        Field::Folder => crate::listing::folder_label(&entry.path).unwrap_or_default(),
        Field::Extension if !entry.is_dir => entry
            .path
            .extension()
            .map(|ext| format!(".{}", ext.to_string_lossy()))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn read_value(
    row: &RowProperties<'_>,
    field: Field,
    reader: &Property<'_>,
    extensions: bool,
    found: bool,
) -> String {
    match field {
        Field::Created | Field::Accessed => reader
            .row_date(row)
            .and_then(format_date)
            .unwrap_or_default(),
        _ if field.deferred() => reader.row_text(row).unwrap_or_default(),
        _ => inline_label(row.entry, field, extensions, found),
    }
}

impl RSExplorer {
    pub(crate) fn all_rows(&self) -> Arc<Vec<Entry>> {
        self.unfiltered
            .clone()
            .unwrap_or_else(|| self.entries.clone())
    }

    pub(crate) fn filter_column(
        &mut self,
        field: Field,
        values: crate::listing::groups::Values,
        cx: &mut Context<Self>,
    ) {
        if self.page.is_some() || !self.committed {
            return;
        }
        self.column_filters.set(field, values);
        self.sort_visible_rows(cx);
        cx.notify();
    }
    pub(crate) fn toggle_field(&mut self, field: Field, cx: &mut Context<Self>) {
        let showing = self.shows_column(field);
        let mut columns = self.columns.clone();
        columns.show(field, !showing);
        self.set_columns(columns, cx);
    }
    pub(crate) fn arrange_fields(
        &mut self,
        field: Field,
        to: Field,
        after: bool,
        cx: &mut Context<Self>,
    ) {
        let mut columns = self.columns.clone();
        columns.reorder(field, to, after);
        self.set_columns(columns, cx);
    }

    pub(crate) fn columns(&self) -> impl Iterator<Item = Field> + '_ {
        self.columns
            .iter(self.has_status, self.search_query().is_some())
    }
    pub(crate) fn measured_columns(&self, scale: f32) -> impl Iterator<Item = (Field, f32)> + '_ {
        self.columns
            .measured(self.has_status, self.search_query().is_some(), scale)
    }
    pub(crate) fn sort_fields(&self) -> Vec<Field> {
        if let Some(own) = self.own_fields() {
            return own.iter().map(|own| own.field).collect();
        }
        let mut fields = if self.page.is_none() {
            self.columns().collect::<Vec<_>>()
        } else {
            vec![Field::Name, Field::Modified, Field::Kind, Field::Size]
        };
        if self.page.is_none() {
            let usual: Vec<_> = self.listed.iter().map(|&(field, _)| field).collect();
            for field in self
                .offered_results()
                .unwrap_or(&usual)
                .iter()
                .copied()
                .chain([self.sort.column])
                .chain(self.grouping.by.map(|by| by.column))
            {
                if !fields.contains(&field) {
                    fields.push(field);
                }
            }
        }
        fields
    }
    pub(crate) fn shows_column(&self, field: Field) -> bool {
        self.columns
            .shows(field, self.has_status, self.search_query().is_some())
    }
    pub(crate) fn table_width(&self, scale: f32) -> f32 {
        self.measured_columns(scale)
            .map(|(_, width)| width)
            .sum::<f32>()
    }
    fn explorer_column_bag(&self) -> Option<&str> {
        self.column_bag
            .as_deref()
            .filter(|_| std::env::var_os("RSEXPLORER_CAPTURE_SESSION").is_none())
    }

    fn remember_columns(&self, cx: &mut Context<Self>) {
        if !self.committed || self.page.is_some() {
            return;
        }
        let bag = self.explorer_column_bag().filter(|_| self.search.is_none());
        let Some(bag) = bag else {
            self.remember_view(cx);
            return;
        };
        let path = self.cwd.clone();
        let columns = self
            .columns
            .explorer_columns(self.has_status, self.icon_scale);
        let result = crate::prefs::save_explorer_columns(path.clone(), bag.to_owned(), columns);
        cx.spawn(async move |this, cx| {
            let error = match result {
                Some(result) => match result.await {
                    Ok(Ok(())) => {
                        let _ = this.update(cx, |_, cx| folders::forget_local_columns(&path, cx));
                        return;
                    }
                    Ok(Err(error)) => error,
                    Err(_) => windows_error(
                        ERROR_PROCESS_ABORTED,
                        "A background task stopped unexpectedly",
                    ),
                },
                None => windows_error(
                    ERROR_PROCESS_ABORTED,
                    "A background task stopped unexpectedly",
                ),
            };
            let _ = this.update(cx, |app, cx| {
                if app.cwd == path && app.page.is_none() && app.search.is_none() {
                    app.error = Some(error);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn remember_view(&self, cx: &mut App) {
        if !self.committed || self.page.is_some() {
            return;
        }
        if self.search.is_some() {
            self.remember_results(cx);
        } else {
            folders::save(
                &self.cwd,
                folders::View {
                    mode: self.folder_view,
                    columns: if self.explorer_column_bag().is_some() {
                        folders::Columns::default()
                    } else {
                        self.columns.clone()
                    },
                    sort: self.sort,
                    group: self.grouping.by,
                    unpicked: false,
                },
                cx,
            );
        }
    }
    pub(crate) fn set_column_width(&mut self, field: Field, width: f32, cx: &mut Context<Self>) {
        self.item_focus.column = 0;
        self.cells.sizing.cancel();
        let before = self.columns.width(field);
        let leading = if self.columns().next() == Some(field) {
            crate::item_view::panel::PADDING
        } else {
            0.
        };
        self.columns.resize(field, width + leading);
        if self.columns.width(field) != before {
            self.remember_columns(cx);
            cx.notify();
        }
    }
    pub(crate) fn set_columns(&mut self, columns: folders::Columns, cx: &mut Context<Self>) {
        if columns == self.columns {
            return;
        }
        self.cells.sizing.cancel();
        self.cells.loading.cancel();
        let hidden_filters = self
            .columns()
            .filter(|&field| {
                self.column_filters.active(field)
                    && !columns.shows(field, self.has_status, self.search.is_some())
            })
            .collect::<Vec<_>>();
        self.columns = columns;
        self.item_focus.column = 0;
        if !hidden_filters.is_empty() {
            for field in hidden_filters {
                self.column_filters.clear(Some(field));
            }
            self.sort_visible_rows(cx);
        }
        self.remember_columns(cx);
        cx.notify();
    }
    pub(crate) fn choose_columns(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(owner) = crate::owner_hwnd(window) else {
            return;
        };
        let scale = window.scale_factor();
        let original = self.columns.clone();
        let directory = self.cwd.clone();
        let status = self.has_status;
        let search = self.search.is_some();
        let folder = directory.clone();
        cx.spawn(async move |this, cx| {
            let result = on_worker("rsexplorer-columns", move || {
                choose(owner, &folder, original, status, search, scale)
            })
            .await;
            let _ = this.update(cx, |app, cx| {
                if app.cwd != directory || app.page.is_some() || app.search.is_some() != search {
                    return;
                }
                match result {
                    Ok(Ok(Some(updated))) => app.set_columns(updated, cx),
                    Ok(Ok(None)) => return,
                    Ok(Err(e)) => app.error = Some(e),
                    Err(e) => app.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn cell_label(&self, index: usize, field: Field) -> SharedString {
        let entry = &self.entries[index];
        // Everything a compressed folder has to say came with the listing.
        if field.deferred() && entry.archive().is_none() {
            return self
                .cells
                .columns
                .data
                .get(&(index, field))
                .cloned()
                .unwrap_or_default();
        }
        inline_label(
            entry,
            field,
            self.show_file_extensions,
            self.search.is_some(),
        )
        .into()
    }
    pub(crate) fn wants_metadata(&self) -> bool {
        self.cells.loading.idle()
    }
    fn property_layout(&self) -> Layout {
        if self.list_view() == crate::folder_views::FolderView::Tiles {
            Layout::Tiles
        } else if self.search_query().is_some() {
            Layout::Search
        } else {
            Layout::Browse
        }
    }
    pub(crate) fn content_fields(&self, index: usize) -> &[ContentField] {
        self.cells
            .content
            .data
            .get(&(index, self.property_layout()))
            .map_or(&[], Vec::as_slice)
    }
    pub(crate) fn tile_revision(&self) -> u64 {
        self.cells.short
    }
    pub(crate) fn rows(&self) -> Rows<'_> {
        Rows(self)
    }
    pub(crate) fn load_content(&mut self, indices: Vec<usize>, cx: &mut Context<Self>) {
        if !self.wants_metadata() {
            return;
        }
        let layout = self.property_layout();
        let limit = 256.max(indices.len() * 2);
        let missing = indices
            .into_iter()
            .filter(|&index| !self.cells.content.data.contains_key(&(index, layout)))
            .take(16)
            .collect::<Vec<_>>();
        if missing.is_empty() {
            return;
        }
        self.load_cells(
            move |entries, cancel| {
                let mut reader = content::Reader::new(layout);
                let mut rows = Vec::new();
                for index in missing {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Some(entry) = entries.get(index) {
                        rows.push((index, reader.fields(entry, cancel)));
                    }
                }
                rows
            },
            move |cells, rows| {
                for (index, fields) in rows {
                    if layout == Layout::Tiles && fields.len() < 2 {
                        cells.short += 1;
                    }
                    cells.content.insert((index, layout), fields, limit);
                }
            },
            cx,
        );
    }
    fn load_cells<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&[Entry], &std::sync::atomic::AtomicBool) -> T + Send + 'static,
        install: impl FnOnce(&mut Cells, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        let cancel = self.cells.loading.start();
        let entries = self.entries.clone();
        cx.spawn(async move |this, cx| {
            let flag = cancel.clone();
            let values = on_worker("rsexplorer-cells", move || work(&entries, &flag)).await;
            let _ = this.update(cx, |app, cx| {
                if app.cells.loading.finish(&cancel)
                    && let Ok(values) = values
                {
                    install(&mut app.cells, values);
                    cx.notify();
                }
            });
        })
        .detach();
    }
    pub(crate) fn load_metadata(
        &mut self,
        indices: Vec<usize>,
        fields: &[Field],
        cx: &mut Context<Self>,
    ) {
        if !self.wants_metadata() || fields.is_empty() || self.source.archive().is_some() {
            return;
        }
        // Keep enough for one complete viewport, even at unusually small DPI.
        // Bound each pending batch so a rapid scroll can't queue the entire listing.
        let limit = MAX_CELLS.max(fields.len() * indices.len() * 2);
        let jobs = indices
            .into_iter()
            .filter_map(|index| {
                let missing = fields
                    .iter()
                    .copied()
                    .filter(|&f| !self.cells.columns.data.contains_key(&(index, f)))
                    .collect::<Vec<_>>();
                (!missing.is_empty()).then_some((index, missing))
            })
            .take(32)
            .collect::<Vec<_>>();
        if jobs.is_empty() {
            return;
        }
        self.load_cells(
            move |entries, flag| {
                let mut result = Vec::new();
                let mut readers = HashMap::new();
                for (index, fields) in jobs {
                    let Some(entry) = entries.get(index) else {
                        continue;
                    };
                    let row = RowProperties::new(entry);
                    for field in fields {
                        if flag.load(Ordering::Relaxed) {
                            return Vec::new();
                        }
                        let reader = readers
                            .entry(field)
                            .or_insert_with(|| Property::reader(field, flag));
                        result.push(((index, field), read_value(&row, field, reader, true, false)));
                    }
                }
                result
            },
            move |cells, values| {
                for (key, value) in values {
                    cells.columns.insert(key, value.into(), limit);
                }
            },
            cx,
        );
    }
    /// Makes a column, or each, as wide as what it says of the rows in view, as File Explorer does.
    pub(crate) fn fit_columns(
        &mut self,
        column: Option<Field>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.item_focus.column = 0;
        let columns = self
            .columns()
            .enumerate()
            .filter(|&(_, field)| column.is_none_or(|c| field == c))
            .map(|(slot, field)| (slot, field, self.field_label(field)))
            .collect::<Vec<_>>();
        let entries: Vec<_> = self
            .details_scroll
            .in_view()
            .into_iter()
            .filter_map(|index| self.entries.get(index).cloned())
            .collect();
        let extensions = self.show_file_extensions;
        let found = self.search.is_some();
        let check = self.layout.checkboxes;
        let scale = window.scale_factor();
        let cancel = self.cells.sizing.start();
        cx.spawn(async move |this, cx| {
            let flag = cancel.clone();
            let values = on_worker("rsexplorer-size-columns", move || {
                let Some(mut measurer) = crate::list_text::Measurer::new(scale) else {
                    return Vec::new();
                };
                let mut result = Vec::new();
                for (slot, field, label) in columns {
                    let first = slot == 0;
                    let inset = crate::item_view::columns::insets(first, check);
                    let mut width = crate::column_header::fit_label(
                        measurer.width(&label),
                        first,
                        check,
                        scale,
                    );
                    if field != Field::Status {
                        let reader = Property::reader(field, &flag);
                        for entry in entries.iter() {
                            if flag.load(Ordering::Relaxed) {
                                return Vec::new();
                            }
                            let row = RowProperties::new(entry);
                            let value = read_value(&row, field, &reader, extensions, found);
                            width = width.max(measurer.width(&value) + inset);
                            if width >= crate::column_header::MAX_WIDTH {
                                break;
                            }
                        }
                    }
                    let margin = if first {
                        crate::item_view::panel::PADDING
                    } else {
                        0.
                    };
                    result.push((field, width.ceil() + margin));
                }
                result
            })
            .await;
            let _ = this.update(cx, |app, cx| {
                if app.cells.sizing.finish(&cancel)
                    && let Ok(widths) = values
                {
                    let mut columns = app.columns.clone();
                    for (field, width) in widths {
                        columns.resize(field, width);
                    }
                    app.set_columns(columns, cx);
                }
            });
        })
        .detach();
    }
}
/// The items of the folder in view with what has been read of them.
pub(crate) struct Rows<'a>(&'a RSExplorer);

impl crate::folder_views::flow::Labels for Rows<'_> {
    fn label_at(&self, index: usize, extensions: bool) -> std::borrow::Cow<'_, str> {
        self.0.entries[..].label_at(index, extensions)
    }
    fn sync_slot(&self, index: usize) -> bool {
        self.0.entries[..].sync_slot(index)
    }
    fn tile_kind(&self, index: usize) -> crate::folder_views::flow::TileKind {
        use crate::folder_views::flow::TileKind;
        let usual = self.0.entries[..].tile_kind(index);
        let read = self.0.cells.content.data.get(&(index, Layout::Tiles));
        match read.map(Vec::len) {
            Some(0) if usual == TileKind::Properties => TileKind::Name,
            Some(1) if usual == TileKind::Properties => TileKind::Property,
            _ => usual,
        }
    }
}
