//! Read provider properties in parallel with file artwork. A row's value is
//! visible only once the entire page and its Windows badges are ready.
use super::{Entry, Navigation, RSExplorer, Snapshot, listing, work::start_worker};
use crate::{
    details::provider_status,
    folder_views::{
        self, FolderView,
        flow::{Body, Flow, Metrics, Rect},
    },
    item_view::columns::STATUS_ICON,
    listing::{ProviderFolder, SortColumn, groups::Grouping},
    prefs::folders::Columns,
    shell_icons::{FirstIcons, IconKey, IconSize, ShellIcons},
};
use futures_channel::oneshot;
use gpui::{App, Context};
use std::{
    collections::HashSet,
    future::poll_fn,
    path::Path,
    pin::{Pin, pin},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::Poll,
    thread,
    time::{Duration, Instant},
};

// Before the first window exists there is no viewport to measure.
const STARTUP_ROWS: usize = 32;

#[derive(Default)]
pub(super) struct Viewport {
    top: f32,
    compact: bool,
    checks: bool,
    mode: Option<FolderView>,
    cached: HashSet<IconKey>,
}

fn visible(mode: FolderView, columns: &Columns) -> Option<FolderView> {
    (mode.spreads() || mode == FolderView::Tiles || columns.shows(SortColumn::Status, true, false))
        .then_some(mode)
}

impl Viewport {
    pub(super) fn for_listing(
        app: &RSExplorer,
        direction: Navigation,
        path: &Path,
        cx: &App,
    ) -> Self {
        let refresh = direction == Navigation::Refresh;
        Self {
            top: if refresh {
                -f32::from(app.details_scroll.scroll.offset().y)
            } else {
                app.journal.folder_top(direction, path)
            },
            compact: app.layout.compact,
            checks: app.layout.checkboxes,
            mode: visible(app.folder_view, &app.columns),
            cached: if refresh && app.has_status {
                ShellIcons::cached_resources(IconSize::new(STATUS_ICON, app.icon_scale), cx)
            } else {
                HashSet::new()
            },
        }
    }

    // Use the same cell layout as the renderer. A fixed number of entries
    // splits tall windows into bands and reads the wrong rows after F5.
    fn rows(
        &self,
        mode: FolderView,
        size: Option<(f32, f32)>,
        scale: f32,
        entries: &[Entry],
        groups: &Grouping,
    ) -> Vec<Entry> {
        let Some((width, height)) = size.filter(|&(w, h)| w > 0. && h > 0.) else {
            return entries
                .iter()
                .take(STARTUP_ROWS)
                .filter(|e| e.sync_pending())
                .cloned()
                .collect();
        };
        let metrics = Metrics {
            revision: 0,
            properties: 0,
            mode,
            scale,
            compact: self.compact,
            checks: self.checks,
            status: true,
            width,
            height,
            row_width: if mode == FolderView::List {
                folder_views::list_insets(self.checks)
            } else {
                width
            },
            count: entries.len(),
        };
        let flow = Flow::new(metrics, groups);
        let top = self.top.clamp(0., (flow.height - height).max(0.));
        let mut rows = Vec::new();
        flow.visit(Rect::at(0., top, width, height), |cell| {
            if let Body::File { index } = cell.body
                && entries[index].sync_pending()
            {
                rows.push(entries[index].clone());
            }
        });
        rows
    }

    pub(super) fn prepare(
        mut self,
        snapshot: &Snapshot,
        size: Option<(f32, f32)>,
        scale: f32,
        known: Option<&crate::shell_icons::Listing>,
    ) -> Option<Box<Pending>> {
        let mode = match &snapshot.view {
            Some(view) => visible(view.mode, &view.columns),
            None => self.mode,
        }?;
        let groups = Grouping {
            groups: snapshot.groups.clone(),
            ..Grouping::default()
        };
        let rows = self.rows(mode, size, scale, &snapshot.entries, &groups);
        let pixels = IconSize::new(STATUS_ICON, scale);
        if let Some(known) = known {
            self.cached.extend(known.resources(pixels));
        }
        Pending::start(rows, pixels, self.cached, snapshot.provider.clone()).map(Box::new)
    }
}

// A second apartment is worthwhile for a full page when both readers can
// bind the folder by ID. Tiny scrolls only need one. No COM object is shared.
fn read_page(
    rows: &[Entry],
    parent: Option<&crate::shell::items::Parent>,
    cancel: &AtomicBool,
) -> Vec<(Entry, u32)> {
    let read = |slice: &[Entry]| {
        let mut values = Vec::with_capacity(slice.len());
        listing::read_status(slice, cancel, parent, |entry, state| {
            values.push((entry.clone(), state))
        });
        values
    };
    if rows.len() < 14 || parent.is_none() {
        return read(rows);
    }
    thread::scope(|scope| {
        let (front, back) = rows.split_at(rows.len().div_ceil(2));
        let Ok(other) = thread::Builder::new()
            .name("rsexplorer-status".into())
            .spawn_scoped(scope, || read(back))
        else {
            return read(rows);
        };
        let mut values = read(front);
        values.extend(other.join().unwrap_or_else(|_| read(back)));
        values
    })
}

struct Batch {
    values: Vec<(Entry, u32)>,
    images: FirstIcons,
}

impl Batch {
    fn publish(self, cx: &mut App) {
        ShellIcons::install_first(self.images, cx);
        for (entry, state) in self.values {
            entry.set_sync_state(state);
        }
    }
}

pub(super) struct Pending {
    cancel: Arc<AtomicBool>,
    started: Instant,
    result: oneshot::Receiver<Batch>,
    ready: Option<Result<Batch, oneshot::Canceled>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Pending {
    fn start(
        rows: Vec<Entry>,
        size: IconSize,
        cached: HashSet<IconKey>,
        parent: Option<ProviderFolder>,
    ) -> Option<Self> {
        if rows.is_empty() {
            return None;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let started = Instant::now();
        let result = start_worker("rsexplorer-status", move || {
            let values = read_page(&rows, parent.as_deref(), &flag);
            let images = if flag.load(Ordering::Relaxed) {
                FirstIcons::default()
            } else {
                FirstIcons::resources(
                    values
                        .iter()
                        .filter_map(|(_, n)| provider_status(*n).map(|(resource, _)| resource)),
                    size,
                    cached,
                )
            };
            Batch { values, images }
        })
        .ok()?;
        Some(Self {
            cancel,
            started,
            result,
            ready: None,
        })
    }

    // Include time spent preparing file artwork in the budget. Even a
    // stalled sync provider must never hold up browsing indefinitely.
    pub(super) async fn first_frame(&mut self, executor: &gpui::BackgroundExecutor) {
        let remaining = Duration::from_millis(60).saturating_sub(self.started.elapsed());
        let mut deadline = pin!(executor.timer(remaining));
        self.ready = poll_fn(|cx| {
            if let Poll::Ready(result) = Pin::new(&mut self.result).poll(cx) {
                return Poll::Ready(Some(result));
            }
            deadline.as_mut().poll(cx).map(|_| None)
        })
        .await;
    }

    pub(super) fn attach(mut self, app: &mut RSExplorer, cx: &mut Context<RSExplorer>) {
        if let Some(ready) = self.ready.take() {
            app.finish_status(ready, cx);
            return;
        }
        app.status_reader.adopt(self.cancel.clone());
        cx.spawn(async move |this, cx| {
            let result = (&mut self.result).await;
            let _ = this.update(cx, |app, cx| {
                if !app.status_reader.finish(&self.cancel) {
                    return;
                }
                app.finish_status(result, cx);
                cx.notify();
            });
        })
        .detach();
    }
}

impl RSExplorer {
    fn finish_status(&mut self, result: Result<Batch, oneshot::Canceled>, cx: &mut App) {
        match result {
            Ok(batch) => batch.publish(cx),
            Err(_) => self.has_status = false,
        }
    }

    pub(crate) fn needs_status(&self) -> bool {
        self.has_status && self.status_reader.idle() && self.search.is_none()
    }

    pub(crate) fn request_status(&mut self, visible: Vec<usize>, cx: &mut Context<Self>) {
        if !self.needs_status() || visible.is_empty() {
            return;
        }
        let size = IconSize::new(STATUS_ICON, self.icon_scale);
        let rows = visible
            .into_iter()
            .filter_map(|i| self.entries.get(i).cloned())
            .collect();
        if let Some(pending) = Pending::start(
            rows,
            size,
            ShellIcons::cached_resources(size, cx),
            self.status_parent.clone(),
        ) {
            pending.attach(self, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::{Record, groups::Group};

    fn pending(count: usize) -> Vec<Entry> {
        let root = std::env::temp_dir();
        (0..count)
            .map(|i| {
                Record::file(
                    root.join(format!("rsexplorer-status-missing-{i}")),
                    true,
                    None,
                    None,
                    true,
                )
            })
            .collect()
    }

    #[test]
    fn refresh_prepares_the_scrolled_page_including_partial_rows() {
        let entries = pending(200);
        let page = |view: &Viewport, height| {
            view.rows(
                FolderView::Details,
                Some((960., height)),
                1.,
                &entries,
                &Grouping::default(),
            )
        };
        let mut view = Viewport {
            top: crate::column_header::row_gap(1.) + 310.5,
            ..Default::default()
        };
        let rows = page(&view, 310.);
        assert!(Arc::ptr_eq(&rows[0], &entries[10]));
        assert!(Arc::ptr_eq(rows.last().unwrap(), &entries[20]));
        assert_eq!(rows.len(), 11);
        view.compact = true;
        view.top = crate::column_header::row_gap(1.) + 422.;
        let rows = page(&view, 1260.);
        assert_eq!(rows.len(), 60);
        assert!(Arc::ptr_eq(&rows[0], &entries[20]));
        assert!(Arc::ptr_eq(rows.last().unwrap(), &entries[79]));
        view.top = 5000.;
        assert!(Arc::ptr_eq(
            page(&view, 250.).last().unwrap(),
            entries.last().unwrap()
        ));
    }

    #[test]
    fn headings_and_already_known_states_are_not_properties_to_read() {
        let entries = pending(25);
        entries[0].set_sync_state(2);
        let groups = Grouping {
            groups: Arc::from([
                Group {
                    label: "First".into(),
                    items: 0..20,
                },
                Group {
                    label: "Second".into(),
                    items: 20..25,
                },
            ]),
            ..Grouping::default()
        };
        let view = Viewport::default();
        let rows = view.rows(
            FolderView::Details,
            Some((800., 110.)),
            1.,
            &entries,
            &groups,
        );
        assert_eq!(rows.len(), 2);
        assert!(Arc::ptr_eq(&rows[0], &entries[1]));
        assert!(Arc::ptr_eq(&rows[1], &entries[2]));
    }

    #[test]
    fn slow_or_cancelled_reads_cannot_publish_part_of_a_page() {
        let entries = pending(6);
        let cancel = AtomicBool::new(false);
        let result = read_page(&entries, None, &cancel);
        assert_eq!(result.len(), entries.len());
        assert!(entries.iter().all(|entry| entry.sync_pending()));
        cancel.store(true, Ordering::Relaxed);
        assert!(read_page(&entries, None, &cancel).is_empty());
        assert!(entries.iter().all(|entry| entry.sync_pending()));
    }

    #[test]
    fn navigating_away_retires_the_earlier_provider_read() {
        let mut job = crate::app::work::Job::default();
        let first = Arc::new(AtomicBool::new(false));
        job.adopt(first.clone());
        let next = job.start();
        assert!(first.load(Ordering::Relaxed));
        assert!(!job.finish(&first));
        assert!(!job.idle());
        assert!(job.finish(&next));
    }
}
