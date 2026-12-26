//! Carry the directory read's picture requests into the viewport. The
//! first draw can take completed images without starting a second read.
use super::{Artwork, IconKey, Image, ShellIcons, disk, load_bitmap, pool, worker};
use gpui::Context;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

type ResultRow = (IconKey, Image);

pub(super) struct Pictures {
    pub(super) writes: Option<Arc<disk::AfterFrame>>,
    keys: std::collections::HashSet<IconKey>,
    results: async_channel::Receiver<ResultRow>,
}

// Under ordinary conditions, all workers finish and publish one frame.
// With a slow file, cap how long already decoded images wait for it.
// This never delays the listing, cached images, or a completed batch.
const MAX_GROUP_WAIT: Duration = Duration::from_millis(210);
impl Pictures {
    pub(super) async fn collect(
        &mut self,
        target: &mut Vec<ResultRow>,
        limit: impl Future<Output = ()>,
    ) {
        for (key, image) in group(&self.results, None, limit).await {
            self.keys.remove(&key);
            target.push((key, image));
        }
    }

    pub(super) fn take_complete(&self, target: &mut Vec<ResultRow>) -> bool {
        if !self.results.is_closed() && self.results.len() < self.keys.len() {
            return false;
        }
        while let Ok(row) = self.results.try_recv() {
            target.push(row);
        }
        true
    }

    pub(super) fn install(self, icons: &mut ShellIcons, cx: &mut Context<ShellIcons>) {
        let mut page = Page::new(self);
        page.slots
            .retain(|key, _| !icons.images.contains_key(key) && !icons.preparing(key));
        if page.slots.is_empty() {
            return;
        }
        let results = page.results.clone();
        icons.pages.push(page);
        cx.spawn(async move |this, cx| {
            loop {
                let next = results.recv().await.ok();
                if !matches!(
                    this.update(cx, |icons, cx| {
                        let Some(index) = icons.page_for(&results) else {
                            return false;
                        };
                        icons.publish(index, next, false, None, cx)
                    }),
                    Ok(true)
                ) {
                    break;
                }
            }
        })
        .detach();
    }
}

struct Slot<Owner> {
    image: Option<Image>,
    owners: Vec<Owner>,
}

// A folder read may begin before Windows knows the viewport. Keep the
// staged results on the UI thread, accessible both from a decoder wakeup
// and from the draw that finally tells us which slots are on screen.
pub(super) struct Page<Owner = gpui::AnyWindowHandle> {
    slots: std::collections::HashMap<IconKey, Slot<Owner>>,
    results: async_channel::Receiver<ResultRow>,
    timer: Option<gpui::Task<()>>,
}

impl<Owner: Copy + Eq> Page<Owner> {
    fn new(pictures: Pictures) -> Self {
        Self {
            slots: pictures
                .keys
                .into_iter()
                .map(|key| {
                    (
                        key,
                        Slot {
                            image: None,
                            owners: Vec::new(),
                        },
                    )
                })
                .collect(),
            results: pictures.results,
            timer: None,
        }
    }

    pub(super) fn keys(&self) -> impl Iterator<Item = &IconKey> {
        self.slots.keys()
    }

    pub(super) fn contains(&self, key: &IconKey) -> bool {
        self.slots.contains_key(key)
    }

    fn watch(&mut self, keys: &[IconKey], owner: Owner, files: bool) -> bool {
        // A scroll supersedes only this window's file requests. A menu
        // or another window can still require an earlier image.
        if files {
            for (key, slot) in &mut self.slots {
                if key.thumb.is_some() {
                    slot.owners.retain(|&other| other != owner);
                }
            }
        }
        let mut active = false;
        for key in keys {
            if let Some(slot) = self.slots.get_mut(key) {
                active = true;
                if !slot.owners.contains(&owner) {
                    slot.owners.push(owner);
                }
            }
        }
        active
    }

    fn take_ready(
        &mut self,
        first: Option<ResultRow>,
        expired: bool,
    ) -> Vec<(IconKey, Slot<Owner>)> {
        for (key, image) in first
            .into_iter()
            .chain(std::iter::from_fn(|| self.results.try_recv().ok()))
        {
            if let Some(slot) = self.slots.get_mut(&key) {
                slot.image = Some(image);
            }
        }
        let done = self.results.is_closed() && self.results.is_empty();
        if !done && !expired {
            let mut visible = false;
            let mut missing = false;
            for slot in self.slots.values() {
                if !slot.owners.is_empty() {
                    visible = true;
                    if slot.image.is_none() {
                        return Vec::new();
                    }
                }
                missing |= slot.image.is_none();
            }
            if !visible && missing {
                return Vec::new();
            }
        }
        self.timer = None;
        // A failed request becomes eligible for the ordinary visible
        // queue only after every worker has released the page.
        self.slots
            .extract_if(|_, slot| done || slot.image.is_some())
            .collect()
    }
}

impl ShellIcons {
    fn page_for(&self, results: &async_channel::Receiver<ResultRow>) -> Option<usize> {
        self.pages
            .iter()
            .position(|page| page.results.same_channel(results))
    }

    pub(super) fn preparing(&self, key: &IconKey) -> bool {
        self.pages.iter().any(|page| page.contains(key))
    }

    pub(super) fn before_draw(
        &mut self,
        keys: &[IconKey],
        owner: gpui::AnyWindowHandle,
        files: bool,
        cx: &mut Context<Self>,
    ) {
        for index in (0..self.pages.len()).rev() {
            if self.pages[index].watch(keys, owner, files) {
                self.publish(index, None, false, Some(owner), cx);
            }
        }
    }

    fn publish(
        &mut self,
        index: usize,
        first: Option<ResultRow>,
        expired: bool,
        drawing: Option<gpui::AnyWindowHandle>,
        cx: &mut Context<Self>,
    ) -> bool {
        let page = &mut self.pages[index];
        let ready = page.take_ready(first, expired);
        let pending = !page.slots.is_empty();
        if !pending {
            self.pages.swap_remove(index);
        } else if page.timer.is_none() && page.slots.values().any(|slot| slot.image.is_some()) {
            let results = page.results.clone();
            page.timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(MAX_GROUP_WAIT).await;
                let _ = this.update(cx, |icons, cx| {
                    if let Some(index) = icons.page_for(&results) {
                        icons.publish(index, None, true, None, cx);
                    }
                });
            }));
        }
        if !ready.is_empty() {
            let mut wake = Vec::new();
            for (key, slot) in ready {
                if let Some(image) = slot.image {
                    self.insert_ahead(key, image);
                }
                for owner in slot.owners {
                    if Some(owner) != drawing && !wake.contains(&owner) {
                        wake.push(owner);
                    }
                }
            }
            for image in self.evict() {
                cx.drop_image(image, None);
            }
            ShellIcons::refresh(wake, cx);
        }
        pending
    }
}

// Take the oldest remaining item when a worker is ready. A slow file
// must not reserve the rest of a row or hold back previous results.
struct Read {
    writes: Option<Arc<disk::AfterFrame>>,
    keys: Vec<IconKey>,
    next: AtomicUsize,
    send: async_channel::Sender<ResultRow>,
}

impl Read {
    fn next(&self) -> Option<&IconKey> {
        if self.send.is_closed() {
            return None;
        }
        self.keys.get(self.next.fetch_add(1, Ordering::Relaxed))
    }

    fn decode(&self, pool: &pool::Pool, session: &mut worker::Session) {
        let mut pending = disk::Batch::default();
        while let Some(key) = self.next() {
            // A Home tile is the Shell icon for a place. Never turn an
            // ordinary preview into an unrestricted thumbnail request.
            let picture = key.thumb.is_some();
            if (picture || key.local_pin())
                && let Some(image) = load_bitmap(key, pool, picture, session, &mut pending)
                && self.send.try_send((key.clone(), image)).is_err()
            {
                break;
            }
        }
        if let Some(writes) = &self.writes {
            writes.queue(pending);
        } else {
            pending.submit();
        }
    }
}

// Ordinary first pages should appear together. If one call stalls, let
// completed pictures through after one interval measured from the first
// result. The last sender closing always releases ready results immediately.
async fn group<T>(
    results: &async_channel::Receiver<T>,
    first: Option<T>,
    limit: impl Future<Output = ()>,
) -> Vec<T> {
    use std::{future::poll_fn, pin::pin, task::Poll};
    let mut limit = pin!(limit);
    let mut ready: Vec<T> = first.into_iter().collect();
    loop {
        let mut next = pin!(results.recv());
        let item = poll_fn(|cx| {
            if let Poll::Ready(result) = next.as_mut().poll(cx) {
                return Poll::Ready(result.ok());
            }
            limit.as_mut().poll(cx).map(|_| None)
        })
        .await;
        let Some(row) = item else { return ready };
        ready.push(row);
    }
}

#[derive(Default)]
struct Decoder {
    worker: worker::Worker,
    // The worker and its current job are the only possible owners.
    // A sibling still reading from the same page never occupies this slot.
    lease: Arc<()>,
}

// Keep the Shell pool small. Local PNGs spend most of their time decoding
// pixels, so a dense page can use additional cores briefly. Five such files
// per worker fit the first draw on the reference 200% viewport.
const SHELL_WORKERS: usize = 3;
const MAX_WORKERS: usize = 6;

fn worker_count(keys: &[IconKey], cores: usize) -> usize {
    let ordinary = keys.len().div_ceil(6).clamp(2, SHELL_WORKERS);
    let pngs = keys
        .iter()
        .filter(|key| key.thumb.is_some() && key.artwork == Artwork::Grid && key.extension == "png")
        .count();
    let local = pngs.div_ceil(5).min(cores / 2).min(MAX_WORKERS);
    ordinary.max(local).min(keys.len()).min(cores)
}

// Shared by live windows. The workers drop their Shell bindings on idle
// and exit when the last window releases its icon cache.
#[derive(Default, Clone)]
pub(super) struct Decoders {
    workers: Arc<Mutex<[Decoder; MAX_WORKERS]>>,
    pub pool: Arc<pool::Pool>,
}

impl Decoders {
    pub fn start(&self, keys: Vec<IconKey>) -> Option<Pictures> {
        if keys.is_empty() {
            return None;
        }
        let limit = std::thread::available_parallelism().map_or(1, usize::from);
        // Even a short row can contain one slow item. Keep a second
        // worker available for its neighbors when the machine allows it.
        let workers = worker_count(&keys, limit);
        let (send, results) = async_channel::bounded(keys.len());
        let read = Arc::new(Read {
            writes: keys
                .iter()
                .any(|key| key.thumb.is_some())
                .then(|| Arc::new(disk::AfterFrame::new())),
            keys,
            next: AtomicUsize::new(0),
            send,
        });
        let mut pool = self.workers.lock().ok()?;
        let mut started = 0;
        for decoder in pool.iter_mut().take(workers.max(SHELL_WORKERS).min(limit)) {
            if Arc::strong_count(&decoder.lease) != 1 {
                continue;
            }
            let lease = decoder.lease.clone();
            let part = read.clone();
            let images = self.pool.clone();
            if decoder.worker.post(Box::new(move |session| {
                let _lease = lease;
                part.decode(&images, session)
            })) {
                started += 1;
                if started == workers {
                    break;
                }
            }
        }
        (started > 0).then(|| Pictures {
            keys: read.keys.iter().cloned().collect(),
            results,
            writes: read.writes.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell_icons::IconSize;

    fn request() -> (Arc<Read>, async_channel::Receiver<(IconKey, Image)>) {
        let keys = (0..35)
            .map(|n| IconKey::place(&format!("test{n}"), IconSize::physical(192)))
            .collect::<Vec<_>>();
        let (send, receive) = async_channel::bounded(keys.len());
        let read = Arc::new(Read {
            writes: None,
            keys,
            send,
            next: AtomicUsize::default(),
        });
        (read, receive)
    }

    #[test]
    fn next_decoder_picks_up_the_nearest_missing_picture() {
        let (read, _frames) = request();
        for row in &read.keys {
            assert!(read.next() == Some(row));
        }
        assert!(read.next().is_none());
    }

    #[test]
    fn a_dropped_folder_cancels_remaining_previews() {
        let (read, frames) = request();
        assert!(read.next().is_some());
        drop(frames);
        assert!(read.next().is_none());
    }

    #[test]
    fn extra_decoders_are_reserved_for_dense_local_picture_grids() {
        let (read, _frames) = request();
        let mut keys = read.keys.clone();
        assert_eq!(worker_count(&keys, 24), SHELL_WORKERS);
        for key in &mut keys {
            key.thumb = key.place.clone();
            key.artwork = Artwork::Grid;
            key.extension = "png".into();
        }
        assert_eq!(worker_count(&keys, 24), MAX_WORKERS);
        assert_eq!(worker_count(&keys, 8), 4);
        assert_eq!(worker_count(&keys, 4), 3);
        assert_eq!(worker_count(&keys, 1), 1);
        assert_eq!(worker_count(&keys[..1], 8), 1);
        assert_eq!(worker_count(&keys[..8], 24), 2);
    }

    #[test]
    fn one_stalled_photo_only_occupies_its_own_worker() {
        let decoders = Decoders::default();
        let (read, _frames) = request();
        let mut jobs = decoders
            .workers
            .lock()
            .unwrap()
            .iter()
            .map(|slot| (slot.lease.clone(), read.clone()))
            .collect::<Vec<_>>();
        assert!(decoders.start(read.keys.clone()).is_none());
        jobs.remove(0);
        assert!(decoders.start(read.keys.clone()).is_some());
    }

    #[test]
    fn first_draw_does_not_split_a_quick_page() {
        use gpui::RenderImage;
        use image::{Frame, RgbaImage};
        let (read, results) = request();
        let pictures = Pictures {
            keys: read.keys.iter().cloned().collect(),
            results,
            writes: None,
        };
        let image = Arc::new(RenderImage::new([Frame::new(RgbaImage::new(1, 1))]));
        let mut ready = Vec::new();
        for key in &read.keys {
            assert!(!pictures.take_complete(&mut ready));
            assert!(ready.is_empty());
            assert!(read.send.try_send((key.clone(), image.clone())).is_ok());
        }
        assert!(pictures.take_complete(&mut ready));
        assert_eq!(ready.len(), read.keys.len());
        assert!(pictures.results.is_empty());
    }

    #[test]
    fn first_paint_drains_ready_icons_and_keeps_only_late_requests() {
        use gpui::RenderImage;
        use image::{Frame, RgbaImage};
        use std::{
            future::ready,
            pin::pin,
            task::{Context, Waker},
        };
        let (read, results) = request();
        let mut pictures = Pictures {
            keys: read.keys.iter().cloned().collect(),
            results,
            writes: None,
        };
        let mut page = Vec::new();
        let image = Arc::new(RenderImage::new([Frame::new(RgbaImage::new(1, 1))]));
        let (late, batch) = read.keys.split_first().unwrap();
        for key in batch {
            assert!(read.send.try_send((key.clone(), image.clone())).is_ok());
        }
        // The deadline has already elapsed. Consume buffered results
        // before checking it, without waiting for the last shell call.
        let mut cx = Context::from_waker(Waker::noop());
        assert!(
            pin!(pictures.collect(&mut page, ready(())))
                .poll(&mut cx)
                .is_ready()
        );
        assert_eq!(page.len(), batch.len());
        assert_eq!(pictures.keys.len(), 1);
        assert!(pictures.keys.contains(late));
        assert!(!pictures.take_complete(&mut page));
        assert!(read.send.try_send((late.clone(), image)).is_ok());
        assert!(pictures.take_complete(&mut page));
        assert_eq!(page.len(), read.keys.len());
        assert!(page.last().is_some_and(|(k, _)| k == late));
    }

    fn pending_page() -> (Arc<Read>, Page<u8>, Image) {
        let (mut read, results) = request();
        for key in &mut Arc::get_mut(&mut read).unwrap().keys {
            key.thumb = key.place.clone();
        }
        let page = Page::new(Pictures {
            keys: read.keys.iter().cloned().collect(),
            results,
            writes: None,
        });
        let image = Arc::new(gpui::RenderImage::new([image::Frame::new(
            image::RgbaImage::new(1, 1),
        )]));
        (read, page, image)
    }

    #[test]
    fn the_first_visible_page_does_not_wait_for_the_next_row() {
        let (read, mut page, image) = pending_page();
        let (visible, extra) = read.keys.split_at(30);
        for key in &visible[..29] {
            assert!(read.send.try_send((key.clone(), image.clone())).is_ok());
        }
        // A decoder wake can stage results before the first layout.
        assert!(page.take_ready(None, false).is_empty());
        assert!(page.watch(visible, 1, true));
        assert!(page.take_ready(None, false).is_empty());
        // The last visible result arrives between the wakeup and paint.
        assert!(
            read.send
                .try_send((visible[29].clone(), image.clone()))
                .is_ok()
        );
        let ready = page.take_ready(None, false);
        assert_eq!(ready.len(), visible.len());
        assert!(
            ready
                .iter()
                .all(|(k, slot)| visible.contains(k) && slot.image.is_some() && slot.owners == [1])
        );
        assert_eq!(page.slots.len(), extra.len());
        assert!(page.watch(extra, 1, true));
        drop(read);
        let missed = page.take_ready(None, false);
        assert_eq!(missed.len(), 5);
        assert!(
            missed
                .iter()
                .all(|(_, slot)| slot.image.is_none() && slot.owners == [1])
        );
        assert!(page.slots.is_empty());
    }

    #[test]
    fn scrolling_or_a_timeout_can_release_a_partial_page() {
        let (read, mut page, image) = pending_page();
        let keys = &read.keys;
        assert!(page.watch(&keys[..2], 1, true));
        assert!(page.watch(&keys[1..2], 2, true));
        assert!(
            page.take_ready(Some((keys[1].clone(), image.clone())), false)
                .is_empty()
        );
        assert!(page.watch(&keys[1..2], 1, true));
        let ready = page.take_ready(None, false);
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].1.owners, [2, 1]);
        assert!(page.watch(&keys[2..4], 2, true));
        assert!(
            page.take_ready(Some((keys[2].clone(), image)), false)
                .is_empty()
        );
        let part = page.take_ready(None, true);
        assert_eq!(part.len(), 1);
        assert!(part[0].0 == keys[2]);
        assert_eq!(part[0].1.owners, [2]);
        assert!(page.contains(&keys[3]));
    }

    #[test]
    fn a_slow_last_file_cannot_hold_the_other_previews() {
        use std::{
            future::{pending, ready},
            pin::pin,
            task::{Context, Waker},
        };
        let (send, results) = async_channel::bounded(3);
        send.try_send(2).unwrap();
        let mut page = pin!(group(&results, Some(1), ready(())));
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(
            page.as_mut().poll(&mut cx),
            std::task::Poll::Ready(vec![1, 2])
        );
        // A late result is still delivered. The channel closes immediately
        // and does not wait on the timer for a completed page.
        send.try_send(4).unwrap();
        drop(send);
        let mut last = pin!(group(&results, Some(3), pending()));
        assert_eq!(
            last.as_mut().poll(&mut cx),
            std::task::Poll::Ready(vec![3, 4])
        );
    }
}
