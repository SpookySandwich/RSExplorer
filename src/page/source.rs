//! Share immutable Shell data across tabs, never selection, sorting or scroll state.
//! An arriving tab can paint the last complete result while a stale source reloads.
//! Transient sources stop their worker when the final tab lets go.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use futures_channel::oneshot;
use gpui::{App, AppContext, Context, Entity, Global, WeakEntity};

use super::shell::{receive, shell_worker};
use crate::shell_icons::{FirstIcons, IconSize, ShellIcons};

/// The private desktop harness supplies a disposable catalog to exercise
/// actual shell operations. A missing fixture must never open a real feed.
#[cfg(feature = "comparison")]
pub(crate) fn fixture(
    cancel: &AtomicBool,
) -> Result<Option<(std::path::PathBuf, Vec<crate::listing::Entry>)>, String> {
    let Some(root) = std::env::var_os("RSEXPLORER_COMPARE_COLLECTION") else {
        return Ok(None);
    };
    let path = std::path::PathBuf::from(root);
    if !path.is_absolute() || !path.is_dir() {
        return Err("Missing comparison folder".into());
    }
    let (rows, _) = crate::listing::read_folder(&path, Default::default(), cancel, false, None)
        .map_err(|e| e.to_string())?;
    Ok(Some((path, rows)))
}

pub(crate) trait Data: Default + Send + 'static {
    const KEEP_WHILE_CLOSED: bool;
    const REVALIDATE_AFTER: Duration;
    // Resolve shared input handles on the UI thread, do all reading on the STA.
    type Input: Send + 'static;
    fn input(cx: &App) -> Self::Input;
    fn known_icons(_: &Self::Input, _: &mut App) -> Option<(IconSize, FirstIcons)> {
        None
    }
    fn first_icons(&self, _: Option<IconSize>, _: &mut App) -> FirstIcons {
        FirstIcons::default()
    }
    fn read(
        input: Self::Input,
        cancel: &AtomicBool,
        preview: Option<oneshot::Sender<Self>>,
    ) -> Result<Self, String>;
}

#[derive(Default)]
pub(crate) struct Source<T: Data> {
    /// What was read last. It stays if it cannot be read again.
    pub snapshot: T,
    failed: bool,
    pub loading: bool,
    /// A view can report the actual monitor and zoom before the worker
    /// returns. Never hold a window or page alive for that hint.
    pub first_size: std::cell::Cell<Option<IconSize>>,
    reload_requested: bool,
    updated: Option<Instant>,
    cancel: Arc<AtomicBool>,
}

enum Shared<T: Data> {
    Session(Entity<Source<T>>),
    Live(WeakEntity<Source<T>>),
}
impl<T: Data> Global for Shared<T> {}

impl<T: Data> Drop for Source<T> {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl<T: Data> Source<T> {
    fn existing(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<Shared<T>>()
            .and_then(|shared| match shared {
                Shared::Session(entity) => Some(entity.clone()),
                Shared::Live(weak) => weak.upgrade(),
            })
    }
    /// Whether what there is so far is only the beginning.
    pub fn partial(&self) -> bool {
        self.loading && self.updated.is_none()
    }
    pub fn refresh_existing(cx: &mut App) {
        if let Some(source) = Self::existing(cx) {
            source.update(cx, Self::refresh);
        }
    }
    pub fn shared(cx: &mut App) -> Entity<Self> {
        if let Some(source) = Self::existing(cx) {
            let state = source.read(cx);
            if !state.loading
                && (state.failed
                    || state
                        .updated
                        .is_none_or(|time| time.elapsed() >= T::REVALIDATE_AFTER))
            {
                source.update(cx, Self::refresh);
            }
            return source;
        }
        let source = cx.new(|cx| {
            let mut source = Self::default();
            source.refresh(cx);
            source
        });
        crate::window_cache::set(
            cx,
            if T::KEEP_WHILE_CLOSED {
                Shared::Session(source.clone())
            } else {
                Shared::Live(source.downgrade())
            },
        );
        source
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        // A completed file operation or library edit can invalidate a query
        // already in flight. Coalesce repeated requests without losing the last
        // change or creating another concurrent provider on the same source.
        if self.loading {
            self.reload_requested = true;
            return;
        }
        self.loading = true;
        self.failed = false;
        let cancel = self.cancel.clone();
        let (preview, first) = oneshot::channel();
        let preview = self.updated.is_none().then_some(preview);
        let input = T::input(cx);
        // A live navigation snapshot can identify artwork before the view
        // or even its worker is ready. Keep the two reads concurrent.
        let early = preview.as_ref().and_then(|_| T::known_icons(&input, cx));
        let result = shell_worker(move || T::read(input, &cancel, preview));
        cx.spawn(async move |this, cx| {
            if let Ok(snapshot) = first.await {
                // Keep enumerating files while the first row is prepared.
                // A slow provider cannot block the UI or hold the view indefinitely.
                let Ok(mut icons) = this.update(cx, |source, cx| {
                    let size = source.first_size.take();
                    if let Some((predicted, icons)) = early
                        && size.is_none_or(|actual| actual == predicted)
                    {
                        return icons;
                    }
                    snapshot.first_icons(size, cx)
                }) else {
                    return;
                };
                icons.collect_ready(cx.background_executor()).await;
                let _ = this.update(cx, |source, cx| {
                    ShellIcons::install_first(icons, cx);
                    source.snapshot = snapshot;
                    cx.notify();
                });
            }
            let result = receive(result).await;
            let _ = this.update(cx, |source, cx| {
                source.loading = false;
                match result {
                    Ok(snapshot) => {
                        source.snapshot = snapshot;
                        source.updated = Some(Instant::now());
                    }
                    // The Shell wrote why to standard error. Explorer has no words for it either.
                    Err(_) => source.failed = true,
                }
                if std::mem::take(&mut source.reload_requested) {
                    source.refresh(cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}
