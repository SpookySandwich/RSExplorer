//! One directory pipeline for the first window, subsequent navigation,
//! sorting and searches. Starting a process can overlap the first local
//! read with renderer creation, without publishing an unverified view.
use super::{Snapshot, arrivals, early, live_listings, results, status};
use crate::shell::windows_error;
use crate::{
    listing::{self, Entry, SortSpec, groups},
    prefs::{self, folders},
    search, shell_icons,
};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};
use windows::Win32::Foundation::ERROR_PROCESS_ABORTED;

#[derive(Clone, PartialEq)]
pub(super) struct Request {
    pub path: PathBuf,
    pub view: Option<folders::View>,
    pub inherit: bool,
    pub sort: SortSpec,
    pub group_by: Option<SortSpec>,
    /// Of the search whose results are read or sorted.
    pub session: Option<results::Session>,
    pub show_hidden: bool,
    pub icon_scale: f32,
    pub viewport: Option<(f32, f32)>,
}

pub(super) enum Input {
    Folder(Option<listing::Previous>, status::Viewport),
    Sort(Arc<Vec<Entry>>, listing::Source),
    Search {
        query: String,
        source: listing::Source,
        filters: search::Filters,
        live: Option<Arc<search::Live>>,
    },
}

impl Request {
    fn opening(path: &Path, preferences: Option<&prefs::Preferences>) -> Self {
        let path = listing::exact_path(path).into_owned();
        let (view, inherit) = folders::opening_view(&path, preferences);
        let show_hidden =
            preferences.map_or_else(listing::explorer_shows_hidden, |prefs| prefs.show_hidden);
        Self::initial(path, view, inherit, show_hidden)
    }

    /// What the first tab of a new window asks for.
    fn initial(path: PathBuf, view: folders::View, inherit: bool, show_hidden: bool) -> Self {
        Self {
            sort: view.sort,
            group_by: view.group,
            view: Some(view),
            session: None,
            inherit,
            path,
            show_hidden,
            icon_scale: shell_icons::initial_scale(),
            viewport: None,
        }
    }

    pub fn read(
        self,
        input: Input,
        kept: Option<arrivals::Kept>,
        known_icons: Option<shell_icons::Listing>,
        column_filters: groups::Filters,
        cancel: &AtomicBool,
    ) -> io::Result<Snapshot> {
        let Self {
            path,
            mut view,
            inherit,
            mut sort,
            mut group_by,
            session,
            show_hidden,
            icon_scale,
            viewport,
        } = self;
        let shown = session
            .as_ref()
            .and_then(|session| session.state.start(&path));
        if let Some(shown) = &shown {
            sort = shown.view.sort;
            group_by = shown.view.group;
        }
        let results_order = session.as_ref().and_then(|session| {
            let (template, picked) = match (&session.state, &shown) {
                (results::State::Known(template), _) => (template, session.picked),
                (_, Some(shown)) => (&shown.template, !shown.view.unpicked),
                _ => return None,
            };
            let source = match &input {
                Input::Sort(_, source) | Input::Search { source, .. } => source,
                Input::Folder(..) => return None,
            };
            let indexed = search::asks_index(&path, source).then(|| session.query.clone());
            Some(results::order(template, sort, picked, indexed))
        });
        let mut types = shell_icons::Associations::default();
        let mut prior = None;
        let mut provider_view = None;
        let mut provider = None;
        let mut fields = listing::Fields::default();
        let (mut entries, source) = match input {
            Input::Sort(cached, source) => {
                let mut entries = cached.as_ref().clone();
                match &results_order {
                    Some(order) => order.arrange(&mut entries, cancel),
                    None => listing::sort_entries(&mut entries, sort, cancel),
                }
                (entries, source)
            }
            Input::Search {
                query,
                source,
                filters,
                live,
            } => {
                if let Some(live) = &live {
                    *live.shown.lock().unwrap_or_else(|e| e.into_inner()) = shown.clone();
                }
                let entries = search::find(
                    (&path, &source),
                    &query,
                    &results_order.unwrap_or_default(),
                    show_hidden,
                    cancel,
                    live.as_deref(),
                    filters,
                )?
                .entries;
                (entries, source)
            }
            Input::Folder(previous, status) => {
                listing::names::look_up(&path);
                provider_view = Some(status);
                prior = previous;
                let folder = listing::read_folder_with(
                    &path,
                    sort,
                    cancel,
                    show_hidden,
                    prior.as_ref(),
                    |names| {
                        if let (Some(view), Some(known)) = (&view, &known_icons) {
                            let points = view
                                .mode
                                .icon_size(icon_scale)
                                .unwrap_or(crate::item_view::columns::ICON);
                            types.start(names, points, icon_scale, &known.keys);
                        }
                    },
                )?;
                provider = folder.provider;
                fields = folder.fields;
                (folder.entries, folder.source)
            }
        };
        let inherited = (source == listing::Source::Disk && !cancel.load(Ordering::Relaxed))
            .then(|| {
                let contents = folders::contents(&entries, provider.is_some());
                Some(view.as_mut()?.inherit(&path, contents, inherit))
            })
            .flatten();
        if inherited.is_some()
            && inherit
            && let Some(view) = &view
        {
            group_by = view.group;
            if view.sort != sort {
                sort = view.sort;
                listing::sort_entries(&mut entries, sort, cancel);
            }
        }
        if let Some(view) = &mut view
            && !fields.is_empty()
            && !cancel.load(Ordering::Relaxed)
        {
            view.inherit_own(&path, &fields, source.usual_view(), inherit);
            // A library of one folder has nothing to tell apart.
            view.group = view
                .group
                .filter(|by| !by.column.is_location() || source.has_locations());
            group_by = view.group;
            if view.sort != sort {
                sort = view.sort;
                listing::sort_entries(&mut entries, sort, cancel);
            }
        }
        let moved = kept.is_some_and(|kept| kept.arrange(&mut entries));
        let (entries, unfiltered) = column_filters.apply(entries, cancel);
        let flat = (group_by.is_some() && unfiltered.is_none()).then(|| Arc::new(entries.clone()));
        let (entries, groups) = groups::partition(entries, group_by, source.roots(), cancel);
        let entries = live_listings::share(entries, prior);
        let order = (!moved && (group_by.is_none() || unfiltered.is_some())).then_some(sort);
        let mut snapshot = Snapshot {
            provider,
            status: None,
            inherited,
            shown: shown.map(Box::new),
            first_icons: Default::default(),
            fields,
            named: None,
            view,
            source,
            order,
            entries,
            groups,
            unfiltered,
            flat,
        };
        if let Some(status) = provider_view
            && !cancel.load(Ordering::Relaxed)
            && snapshot.source.has_status(&snapshot.entries)
        {
            snapshot.status = status.prepare(&snapshot, viewport, icon_scale, known_icons.as_ref());
        }
        if let (Some(view), Some(known)) = (&snapshot.view, known_icons) {
            let entries = &snapshot.entries;
            let points = view
                .mode
                .icon_size(icon_scale)
                .unwrap_or(crate::item_view::columns::ICON);
            let visible = viewport.map_or(entries.len(), |size| {
                view.mode.first_page(size, entries.len(), icon_scale)
            });
            snapshot.first_icons = shell_icons::FirstIcons::load(
                &entries[..visible],
                snapshot.source == listing::Source::Disk
                    && (points < 32. || view.mode.spreads())
                    && crate::shell::content::fixed_drive(&path),
                points,
                icon_scale,
                known,
                types,
                cancel,
            );
        }
        Ok(snapshot)
    }
}

/// The folder of a window that is still being made. Its lifetime ends when the window is there.
/// The normal listing takes over if the window shows something else or in another way.
pub(crate) struct Opening {
    request: Request,
    pub(super) cancel: Arc<AtomicBool>,
    result: early::Receiver<io::Result<Snapshot>>,
    /// Read, but not to be shown yet.
    held: Option<io::Result<Snapshot>>,
}

impl gpui::Global for Opening {}

impl Opening {
    /// How long a window that is about to be drawn waits for its files: less than drawing it
    /// without them and once more with them takes.
    const PATIENCE: std::time::Duration = std::time::Duration::from_millis(12);

    /// Before there is a window, or anything else to ask.
    pub(crate) fn start(path: &Path, preferences: Option<&prefs::Preferences>) -> Option<Self> {
        Self::readable(path).then(|| {
            Self::spawn(
                Request::opening(path, preferences),
                None,
                Default::default(),
            )
        })?
    }

    /// Reads the folder a new window opens with while the window is made.
    pub(crate) fn ahead(
        path: &Path,
        show_hidden: bool,
        size: Option<super::PaneSize>,
        cx: &mut gpui::App,
    ) {
        if cx.has_global::<Self>() || !Self::readable(path) {
            return;
        }
        let path = listing::exact_path(path).into_owned();
        let (view, inherit) = folders::initial(&path, cx);
        let known = shell_icons::ShellIcons::known_for_listing(&path, cx);
        let prior = cx
            .try_global::<live_listings::LiveListings>()
            .and_then(|views| views.find(&path));
        let mut request = Request::initial(path, view, inherit, show_hidden);
        if let Some(size) = size {
            request.icon_scale = size.scale;
            request.viewport = Some(size.area);
        }
        if let Some(opening) = Self::spawn(request, prior, known) {
            cx.set_global(opening);
        }
    }

    fn readable(path: &Path) -> bool {
        path.is_absolute() && crate::shell::content::fixed_drive(path)
    }

    fn spawn(
        request: Request,
        prior: Option<listing::Previous>,
        known: shell_icons::Listing,
    ) -> Option<Self> {
        let cancel = Arc::new(AtomicBool::new(false));
        let (publish, result) = early::channel();
        let pending = request.clone();
        let stopped = cancel.clone();
        thread::Builder::new()
            .name("rsexplorer-listing".into())
            .spawn(move || {
                publish.send(pending.read(
                    Input::Folder(prior, status::Viewport::default()),
                    None,
                    Some(known),
                    groups::Filters::default(),
                    &stopped,
                ));
            })
            .ok()?;
        Some(Self {
            request,
            cancel,
            result,
            held: None,
        })
    }

    pub(super) fn take(request: &Request, cx: &mut gpui::App) -> Option<Self> {
        cx.try_global::<Self>()
            .filter(|early| early.request == *request)?;
        Some(cx.remove_global::<Self>())
    }

    /// The files, if they are there or about to be. Those of a sync provider are shown together
    /// with their states, which take longer.
    pub(super) fn ready(&mut self) -> Option<io::Result<Snapshot>> {
        if !self.result.wait(Self::PATIENCE) {
            return None;
        }
        let read = self.result.now()?;
        if matches!(&read, Ok(snapshot) if snapshot.status.is_some()) {
            self.held = Some(read);
            return None;
        }
        Some(read)
    }

    pub(super) async fn receive(mut self) -> io::Result<Snapshot> {
        if let Some(held) = self.held.take() {
            return held;
        }
        self.result.await.unwrap_or_else(|| {
            Err(io::Error::other(windows_error(
                ERROR_PROCESS_ABORTED,
                "A background task stopped unexpectedly",
            )))
        })
    }

    pub(crate) fn cancel(self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub(crate) fn discard_unused(cx: &mut gpui::App) {
        if cx.has_global::<Self>() {
            cx.remove_global::<Self>().cancel();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_skips_virtual_relative_and_network_paths() {
        for target in [
            listing::HOME_PLACE,
            "local",
            r"C:relative",
            r"\\server\share\remote",
        ] {
            assert!(Opening::start(Path::new(target), None).is_none());
        }
    }

    #[test]
    fn a_saved_view_must_match_the_window_taking_over_the_read() {
        let mut preferences = prefs::Preferences::default();
        preferences.show_hidden = !preferences.show_hidden;
        preferences.sort.descending = true;
        let request = Request::opening(Path::new(r"C:\Pictures"), Some(&preferences));
        assert_eq!(request.show_hidden, preferences.show_hidden);
        assert_eq!(request.sort, preferences.sort);
        let mut changed = request.clone();
        changed.icon_scale += 0.25;
        assert!(changed != request);
        changed = request.clone();
        changed.show_hidden = !changed.show_hidden;
        assert!(changed != request);
        changed = request.clone();
        changed.path.push("Next");
        assert!(changed != request);
    }
}
