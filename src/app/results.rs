//! How the results of a search are shown. Windows has a template for each type of folder, and
//! Explorer keeps what was last chosen for the results of each folder apart from the folder's
//! own view. Both are settled on the listing worker, before the first result is on screen.
use super::{Columns, FolderView, RSExplorer, SortColumn, SortSpec};
use crate::{
    listing::Entry,
    prefs::folders,
    search::Order,
    shell::{properties, view_settings},
};
use gpui::App;
use std::{path::Path, sync::Arc};

/// What Windows starts with.
#[derive(Debug, PartialEq)]
pub(super) struct Template {
    pub mode: FolderView,
    pub columns: Columns,
    pub order: Order,
    /// The columns the Sort and Group by menus offer.
    pub offered: Vec<SortColumn>,
}

impl Default for Template {
    fn default() -> Self {
        Self {
            mode: FolderView::Content,
            columns: Columns::default(),
            order: Order::default(),
            offered: Vec::new(),
        }
    }
}

impl Template {
    fn read(path: &Path, files: &[Entry]) -> Self {
        if path == Path::new(crate::listing::GALLERY_PLACE) {
            return Self {
                mode: FolderView::Tiles,
                ..Self::default()
            };
        }
        let Some(found) = view_settings::results(path, folders::contents(files, false)) else {
            return Self::default();
        };
        let mut order = found.sort.iter().filter_map(|(name, descending)| {
            Some(SortSpec {
                column: SortColumn::named(name)?,
                descending: *descending,
            })
        });
        Self {
            mode: found.mode.map_or(FolderView::Content, Into::into),
            columns: Columns::from_template(&found.columns).unwrap_or_default(),
            order: Order {
                by: order.next().unwrap_or_default(),
                then: order.collect(),
                indexed: None,
            },
            offered: found
                .offered
                .iter()
                .filter_map(|name| SortColumn::named(name))
                .collect(),
        }
    }
}

/// The view a search session starts with.
#[derive(Clone, Debug)]
pub(crate) struct Shown {
    pub(super) template: Arc<Template>,
    pub(super) view: folders::View,
}

/// What the worker has to know of a search to show and sort its results.
#[derive(Clone, PartialEq)]
pub(super) struct Session {
    pub query: String,
    /// Whether the user has picked what to sort by.
    pub picked: bool,
    pub state: State,
}

#[derive(Clone)]
pub(super) enum State {
    /// Its first search. Holds what was last chosen for the folder, and the folder's own items,
    /// which can tell its type.
    New(Option<folders::View>, Arc<Vec<Entry>>),
    Known(Arc<Template>),
}

impl PartialEq for State {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::New(a, files), Self::New(b, others)) => a == b && Arc::ptr_eq(files, others),
            (Self::Known(a), Self::Known(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl State {
    /// The view to start with, for a new session.
    pub fn start(&self, path: &Path) -> Option<Shown> {
        let Self::New(saved, files) = self else {
            return None;
        };
        let template = Template::read(path, files);
        let view = match saved {
            Some(saved) => folders::View {
                columns: if saved.columns == Columns::default() {
                    template.columns.clone()
                } else {
                    saved.columns.clone()
                },
                ..saved.clone()
            },
            None => folders::View {
                mode: template.mode,
                columns: template.columns.clone(),
                sort: template.order.by,
                group: None,
                unpicked: true,
            },
        };
        Some(Shown {
            template: Arc::new(template),
            view,
        })
    }
}

/// How the results are ordered: as the template says, or by a column the user has picked, with
/// what Windows sorts by where that is the same.
pub(super) fn order(
    template: &Template,
    sort: SortSpec,
    picked: bool,
    indexed: Option<String>,
) -> Order {
    if !picked {
        return Order {
            indexed,
            ..template.order.clone()
        };
    }
    Order {
        by: sort,
        indexed,
        then: properties::tie_breakers(sort.column.canonical())
            .iter()
            .filter_map(|(name, descending)| {
                Some(SortSpec {
                    column: SortColumn::named(name)?,
                    descending: *descending != sort.descending,
                })
            })
            .collect(),
    }
}

impl RSExplorer {
    pub(super) fn results_session(&self, cx: &App) -> Option<Session> {
        let search = self.search.as_ref()?;
        Some(Session {
            query: search.query.clone(),
            picked: search.picked,
            state: match &search.template {
                Some(template) => State::Known(template.clone()),
                None => State::New(
                    folders::results(&self.cwd, cx),
                    Arc::clone(&search.folder_entries),
                ),
            },
        })
    }

    pub(super) fn show_results_as(&mut self, shown: Shown) {
        let Some(search) = self.search.as_mut().filter(|s| s.template.is_none()) else {
            return;
        };
        search.view = shown.view.mode;
        search.template = Some(shown.template);
        self.columns = shown.view.columns;
        search.picked = !shown.view.unpicked;
        self.sort = shown.view.sort;
        self.grouping.by = shown.view.group;
    }

    pub(super) fn remember_results(&self, cx: &mut App) {
        let Some(search) = &self.search else {
            return;
        };
        let Some(template) = &search.template else {
            return;
        };
        folders::save_results(
            &self.cwd,
            folders::View {
                mode: search.view,
                columns: if self.columns == template.columns {
                    Columns::default()
                } else {
                    self.columns.clone()
                },
                sort: self.sort,
                group: self.grouping.by,
                unpicked: !search.picked,
            },
            cx,
        );
    }

    /// The columns the Sort and Group by menus list for results.
    pub(super) fn offered_results(&self) -> Option<&[SortColumn]> {
        self.search
            .as_ref()?
            .template
            .as_ref()
            .map(|template| template.offered.as_slice())
            .filter(|offered| !offered.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_start_as_windows_shows_them_and_ties_follow_its_rules() {
        let template = Template::read(Path::new(r"C:\"), &[]);
        assert_eq!(template.mode, FolderView::Content);
        assert_eq!(template.order.by.column.canonical(), "System.Search.Rank");
        assert_eq!(
            template
                .order
                .then
                .iter()
                .map(|by| (by.column, by.descending))
                .collect::<Vec<_>>(),
            [(SortColumn::Modified, true), (SortColumn::Name, false)]
        );
        assert_eq!(
            template.columns.iter(true, true).collect::<Vec<_>>(),
            [
                SortColumn::Name,
                SortColumn::Modified,
                SortColumn::Kind,
                SortColumn::Size,
                SortColumn::Folder
            ]
        );
        assert_eq!(template.offered.len(), 10);

        // Relevance picked by hand no longer goes on to the newest.
        let rank = template.order.by;
        assert_eq!(order(&template, rank, false, None), template.order);
        assert!(order(&template, rank, true, None).then.is_empty());
        let by = |column, descending| {
            let sort = SortSpec { column, descending };
            order(&template, sort, true, None).then
        };
        let newest = |descending| SortSpec {
            column: SortColumn::Modified,
            descending,
        };
        assert_eq!(by(SortColumn::Authors, false)[0], newest(true));
        assert_eq!(by(SortColumn::Authors, true)[0], newest(false));
        assert!(by(SortColumn::Size, true).is_empty());
        assert_eq!(by(SortColumn::Kind, true)[0].column, SortColumn::Name);
        assert!(by(SortColumn::Kind, true)[0].descending);
    }
}
