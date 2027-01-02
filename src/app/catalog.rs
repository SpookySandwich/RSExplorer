//! Window and tab state must not own independent copies of the Shell's
//! registered file types, drives or Quick access. Refresh one snapshot per
//! process and deliver changes to every live tab, including detached tabs.
use super::{RSExplorer, on_worker, work::start_worker};
use crate::shell::commands::History;
use crate::{
    listing::{self, Location},
    places_cache,
    shell::{self, NewType, home::QuickAccess},
};
use futures_channel::oneshot;
use gpui::{App, AppContext, Context, Entity, Global, Subscription, Task};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// One read of the places. Windows takes a third of a second and much of the processor for the
/// first one, so it follows the first picture of a window, unless that shows Home.
struct Reading {
    quick: Arc<QuickAccess>,
    started: Option<std::io::Result<oneshot::Receiver<Option<Vec<Location>>>>>,
}

impl Reading {
    fn later(confirm: bool) -> Self {
        Self {
            quick: Arc::new(QuickAccess::new(confirm)),
            started: None,
        }
    }

    fn now(confirm: bool) -> Self {
        let mut reading = Self::later(confirm);
        reading.started = Some(Self::start(&reading.quick));
        reading
    }

    fn start(
        quick: &Arc<QuickAccess>,
    ) -> std::io::Result<oneshot::Receiver<Option<Vec<Location>>>> {
        let read = quick.clone();
        start_worker("rsexplorer-locations", move || {
            let places = listing::locations(&read)?;
            places_cache::save(&places, listing::explorer_shows_hidden());
            Some(places)
        })
    }
}

struct Shared(Entity<Catalog>);
impl Global for Shared {}

pub(crate) struct Catalog {
    places: Arc<Vec<Location>>,
    types: Option<Arc<Vec<NewType>>>,
    places_updated: Option<Instant>,
    reading: bool,
    pending: Option<bool>,
    quick: Arc<QuickAccess>,
    pub(super) history: History,
    checking_history: bool,
    check_again: bool,
    _drives: Option<Task<()>>,
}

impl Catalog {
    pub(super) fn shared(cx: &mut App) -> Entity<Self> {
        if let Some(Shared(catalog)) = cx.try_global::<Shared>() {
            let catalog = catalog.clone();
            let state = catalog.read(cx);
            if !state.reading
                && state
                    .places_updated
                    .is_none_or(|t| t.elapsed() > Duration::from_secs(30))
            {
                catalog.update(cx, |state, cx| state.refresh(false, cx));
            }
            return catalog;
        }
        Self::prepare(false)(cx)
    }

    /// For a window that is about to show Home, which waits for the pins among the places.
    pub(super) fn begin(cx: &mut App) {
        if cx.has_global::<Shared>() {
            Self::shared(cx);
        } else {
            Self::prepare(true)(cx);
        }
    }

    /// Snapshot the same rows for the navigation tree and the Shell image
    /// request. Let the image work overlap creation of the first window.
    pub(crate) fn prepare(home: bool) -> impl FnOnce(&mut App) -> Entity<Self> {
        let places = Arc::new(
            places_cache::load()
                .filter(|stored| stored.show_hidden == listing::explorer_shows_hidden())
                .map_or_else(listing::initial_locations, |stored| stored.locations),
        );
        let icons = crate::shell_icons::FirstIcons::navigation(places.clone());
        let reading = if home {
            Reading::now(false)
        } else {
            Reading::later(false)
        };
        move |cx| {
            crate::shell_icons::ShellIcons::prepare(icons, cx);
            Self::start(places, reading, cx)
        }
    }

    fn start(places: Arc<Vec<Location>>, reading: Reading, cx: &mut App) -> Entity<Self> {
        let catalog = cx.new(|cx| {
            let mut result = Self {
                places,
                types: None,
                places_updated: None,
                reading: false,
                pending: None,
                quick: Arc::default(),
                history: History::default(),
                checking_history: false,
                check_again: false,
                _drives: None,
            };
            result.follow(reading, false, cx);
            // Prepare native menus in parallel with the initial listing.
            // Never start loading one from a menu row's click or hover.
            result.refresh_history(cx);
            cx.spawn(async move |this, cx| {
                let types = on_worker("rsexplorer-new-types", shell::new_types)
                    .await
                    .unwrap_or_default();
                let _ = this.update(cx, |state, cx| {
                    state.types = Some(Arc::new(types));
                    cx.notify();
                });
            })
            .detach();
            result._drives = Some(Self::follow_drives(cx));
            result
        });
        crate::window_cache::set(cx, Shared(catalog.clone()));
        catalog
    }

    /// A drive that is plugged in or taken away shows at once in the navigation pane and in This
    /// PC, in every window.
    fn follow_drives(cx: &mut Context<Self>) -> Task<()> {
        /// The first window has better things to do.
        const START: Duration = Duration::from_secs(1);
        /// One drive is several pieces of news.
        const SETTLE: Duration = Duration::from_millis(200);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(START).await;
            let Some(news) = shell::drives::News::listen().await else {
                return;
            };
            while news.next().await {
                cx.background_executor().timer(SETTLE).await;
                let seen = this.update(cx, |state, cx| {
                    state.refresh(false, cx);
                    crate::volumes::Volumes::shared(cx).update(cx, |drives, cx| drives.refresh(cx));
                });
                if seen.is_err() {
                    return;
                }
            }
        })
    }

    pub(super) fn subscribe(catalog: &Entity<Self>, cx: &mut Context<RSExplorer>) -> Subscription {
        cx.observe(catalog, move |app, catalog, cx| {
            let state = catalog.read(cx);
            app.locations = state.places.clone();
            app.new_types = state.types.clone();
            cx.notify();
        })
    }

    /// Only share live Shell rows with Home. A disk snapshot may be useful
    /// for icons but must never supply actions or identities to the page.
    pub(crate) fn quick_access(cx: &App, age: Duration) -> Arc<QuickAccess> {
        cx.try_global::<Shared>()
            .map(|shared| shared.0.read(cx))
            .filter(|catalog| catalog.pending.is_none() && catalog.quick.current(age))
            .map(|catalog| catalog.quick.clone())
            .unwrap_or_default()
    }

    pub(super) fn locations(&self) -> Arc<Vec<Location>> {
        self.places.clone()
    }
    pub(super) fn types(&self) -> Option<Arc<Vec<NewType>>> {
        self.types.clone()
    }

    pub(super) fn activate(&mut self, cx: &mut Context<Self>) {
        if !self.checking_history {
            self.refresh_history(cx);
        }
    }

    pub(super) fn refresh_history(&mut self, cx: &mut Context<Self>) {
        if self.checking_history {
            self.check_again = true;
            return;
        }
        self.checking_history = true;
        cx.spawn(async move |this, cx| {
            let updated = on_worker("rsexplorer-undo-state", History::current).await;
            let _ = this.update(cx, |state, cx| {
                state.checking_history = false;
                if let Ok(updated) = updated
                    && state.history != updated
                {
                    state.history = updated;
                    cx.notify();
                }
                if std::mem::take(&mut state.check_again) {
                    state.refresh_history(cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn refresh(&mut self, confirm: bool, cx: &mut Context<Self>) {
        // Preserve a pin change even if a second refresh was requested while
        // the old scan was finishing. A stale scan must never win this race.
        if self.reading {
            self.pending = Some(confirm || self.pending.unwrap_or(false));
            return;
        }
        self.follow(Reading::later(confirm), confirm, cx);
    }

    fn follow(&mut self, reading: Reading, confirm: bool, cx: &mut Context<Self>) {
        self.reading = true;
        self.quick = reading.quick.clone();
        cx.spawn(async move |this, cx| {
            let started = reading
                .started
                .unwrap_or_else(|| Reading::start(&reading.quick));
            let result = match started {
                Ok(places) => places.await.ok().flatten(),
                Err(_) => None,
            };
            let applied = this.update(cx, |state, cx| {
                state.reading = false;
                if let Some(places) = result {
                    state.places = Arc::new(places);
                    state.places_updated = Some(Instant::now());
                    cx.notify();
                }
                if let Some(again) = state.pending.take() {
                    state.refresh(again, cx);
                }
            });
            // One read per pin command, independent of the number of
            // observing tabs. Leave the catalog update before reading it.
            if confirm && applied.is_ok() {
                cx.update(crate::home::invalidate);
            }
        })
        .detach();
    }
}
