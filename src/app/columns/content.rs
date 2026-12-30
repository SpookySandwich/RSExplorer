//! The Shell, not the item's icon or perceived type, chooses which
//! properties appear and where. Use the listing for fields it already has.
//! Only ask for a property store if the registered layout has other fields.
use super::{Entry, RowProperties, format_date, format_size};
use crate::locale::{Text, tr};
use crate::shell::properties::{self, ContentColumns, Layout, Template};
use std::{
    collections::HashMap,
    ffi::OsString,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::item_view::ContentField;

pub(super) struct Reader {
    layout: Layout,
    siblings: crate::shell::items::Siblings,
    columns: Option<ContentColumns>,
    templates: HashMap<Option<OsString>, Template>,
}

impl Reader {
    pub(super) fn new(layout: Layout) -> Self {
        Self {
            layout,
            siblings: Default::default(),
            columns: ContentColumns::new(layout),
            templates: HashMap::new(),
        }
    }

    fn template(
        &mut self,
        row: &RowProperties<'_>,
    ) -> Option<(&Template, &crate::shell::items::Siblings)> {
        use std::collections::hash_map::Entry as Map;
        let columns = self.columns.as_ref()?;
        if row.entry.shortcut() {
            return None;
        }
        let extension = (!row.entry.is_dir)
            .then(|| crate::listing::extension(&row.entry.path).to_ascii_lowercase());
        let template = match self.templates.entry(extension) {
            Map::Occupied(known) => known.into_mut(),
            Map::Vacant(vacant) => vacant.insert(columns.template(row.item(&self.siblings)?)?),
        };
        Some((template, &self.siblings))
    }

    pub(super) fn fields(&mut self, entry: &Entry, cancel: &AtomicBool) -> Vec<ContentField> {
        let row = RowProperties::new(entry);
        let date = || entry.modified.and_then(format_date);
        let folder = || {
            entry
                .path
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
        };
        let size = || entry.size.filter(|_| !entry.is_dir).map(format_size);
        let layout = self.layout;
        let search = layout == Layout::Search;
        let tiles = layout == Layout::Tiles;
        let Some((template, siblings)) = self.template(&row) else {
            // Remote paths, links and Shell namespaces may have no local
            // item. Leave their contents alone and use listing data only.
            let mut fields = Vec::with_capacity(3);
            if search {
                if let Some(path) = folder() {
                    fields.push(ContentField::new(2, "", path));
                }
            } else if !entry.is_dir {
                fields.push(ContentField::new(1, tr(Text::Type), entry.kind.clone()));
            }
            if !tiles && let Some(value) = date() {
                fields.push(ContentField::new(
                    if search { 1 } else { 4 },
                    tr(Text::DateModified),
                    value,
                ));
            }
            if let Some(value) = size() {
                fields.push(ContentField::new(
                    if search { 4 } else { 5 },
                    tr(Text::Size),
                    value,
                ));
            }
            fields.sort_by_key(|f| f.slot);
            return fields;
        };
        template
            .iter()
            .enumerate()
            .filter_map(|(i, field)| {
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let field = field.as_ref()?;
                let slot = i + 1;
                let said = |value: gpui::SharedString| {
                    if tiles || field.label.is_empty() {
                        // Its registered name, for a template that shows none.
                        let name = crate::listing::SortColumn::named(&field.name)
                            .map_or(field.label.as_str(), |column| column.label());
                        ContentField::untitled(slot, name, value)
                    } else {
                        ContentField::new(slot, &field.label, value)
                    }
                };
                match field.name.as_str() {
                    "System.DateModified" => Some(said(date()?.into())),
                    "System.Size" => Some(said(size()?.into())),
                    "System.ItemFolderPathDisplay" => Some(said(folder()?.into())),
                    "System.ItemTypeText" => Some(said(entry.kind.clone().into())),
                    _ => {
                        let raw = properties::formatted(row.store(siblings)?, &field.key)?;
                        let value = raw.lines().next()?.trim();
                        if value.is_empty() {
                            return None;
                        }
                        let value = &value[..value.floor_char_boundary(1024)];
                        Some(said(value.to_string().into()))
                    }
                }
            })
            .take(if tiles { 2 } else { 5 })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::Record;

    #[test]
    fn fallback_uses_only_listing_fields_and_search_shows_location() {
        let entry = Record::file(
            r"\\sample.invalid\docs\sub\Report.txt".into(),
            false,
            Some(80),
            Some(std::time::SystemTime::now()),
            false,
        );
        let cancel = AtomicBool::new(false);
        let mut reader = Reader {
            layout: Layout::Search,
            siblings: Default::default(),
            columns: None,
            templates: HashMap::new(),
        };
        let fields = reader.fields(&entry, &cancel);
        assert_eq!(
            fields.iter().map(|field| field.slot).collect::<Vec<_>>(),
            [1, 2, 4]
        );
        assert_eq!(fields[1].value.as_ref(), r"\\sample.invalid\docs\sub");
        assert!(fields[1].label.is_empty());
        reader.layout = Layout::Browse;
        let fields = reader.fields(&entry, &cancel);
        assert_eq!(
            fields.iter().map(|field| field.slot).collect::<Vec<_>>(),
            [1, 4, 5]
        );
    }
}
