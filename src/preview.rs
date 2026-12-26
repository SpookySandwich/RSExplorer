//! The preview pane. It shows what File Explorer's shows: a file drawn by the
//! handler Windows has registered for its type, the picture of a type that has
//! pictures, or one of Windows' own sentences.
use crate::locale::{Text as Words, tr, trf};
use futures_channel::oneshot;
use gpui::{
    App, Context, FocusHandle, Global, InteractiveElement, IntoElement, ParentElement, Render,
    RenderImage, Role, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, px,
    rgb,
};
use image::{DynamicImage, Frame, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage};
use std::{
    collections::VecDeque,
    fs::symlink_metadata,
    io::{Cursor, Read},
    mem::size_of,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::SIZE,
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS,
            DeleteDC, DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC,
        },
        UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY},
    },
    core::{GUID, PCWSTR},
};

use crate::{
    fluent::Theme,
    listing::Entry,
    native_view::NativeView,
    pane_message,
    prefs::Side,
    shell::{
        self,
        preview::{
            Command, Event, Failure, Kind, Treatment,
            client::{Host, News},
        },
    },
    shell_icons,
};

/// A larger picture is made smaller as it is read: to the first of these that
/// is enough for the pane. File Explorer reads 1024 at 100% and 2048 at 200%.
const IMAGE_EDGES: [u32; 3] = [1024, 2048, 2560];
const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_DECODE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_INPUT_EDGE: u32 = 8_192;
/// All the pictures kept for later, in every tab.
const CACHED_BYTES: usize = 24 * 1024 * 1024;
/// They are there for going back and forth through a selection. When none was asked for in this
/// time, only the latest stays, and those on show in another window.
const CACHED_FOR: Duration = Duration::from_secs(60);

/// The first file is opened at once. While others follow within this time,
/// File Explorer waits for the selection to rest.
const REST: Duration = Duration::from_millis(300);
/// The old preview stays until the new one is ready, but not for longer.
const STALE: Duration = Duration::from_secs(1);
/// Word can take a while to start. A handler that takes longer has hung.
const HANDLER_LIMIT: Duration = Duration::from_secs(30);
const PICTURE_LIMIT: Duration = Duration::from_secs(12);
/// How often a handler on show is looked after.
const TEND: Duration = Duration::from_secs(2);
/// Handlers that are still busy with files the user has passed.
const MAX_HOSTS: usize = 3;

pub(crate) struct Preview {
    entry: Option<Entry>,
    display: Display,
    generation: u64,
    cancel: Option<Arc<AtomicBool>>,
    /// Until then the selection counts as still moving.
    rest: Option<Instant>,
    /// The details pane wants only a picture.
    pictures: bool,
    /// Whether it is known what there is to show of the file.
    settled: bool,
    /// The marked file the user chose to preview anyway.
    trusted: Option<PathBuf>,
    width: f32,
    /// The pane in device pixels, once it has been laid out, and its scale.
    area: Option<Area>,
    mounted: Option<Mount>,
    /// The size a picture is being mounted for.
    mounting: Option<Area>,
    hosted: Hosted,
}

#[derive(Clone, Copy, PartialEq)]
struct Area {
    size: (u32, u32),
    scale: f32,
}

/// The picture at the size it is drawn, with its frame.
struct Mount {
    area: Area,
    image: Arc<RenderImage>,
    left: i32,
    top: i32,
}

/// The handler's side of the pane.
struct Hosted {
    view: Option<NativeView>,
    slots: Vec<Slot>,
    news: async_channel::Sender<News>,
    focus: async_channel::Sender<()>,
    side: Option<FocusHandle>,
    /// A file to open as soon as the pane has a window and a size.
    next: Option<Order>,
    ticket: u32,
    /// The file being opened, then the file being shown.
    awaiting: Option<u32>,
    showing: Option<u32>,
}

#[derive(Clone)]
struct Order {
    class: GUID,
    low: bool,
    path: PathBuf,
    /// What is in a file inside a compressed folder.
    contents: Option<Arc<[u8]>>,
}

struct Slot {
    host: Host,
    /// The newest file it was given.
    order: Order,
    ticket: u32,
    /// The file it is working on, which may be one before that.
    working: Option<u32>,
}

#[derive(Clone)]
pub(crate) struct Picture {
    pub(crate) image: Arc<RenderImage>,
    treatment: Treatment,
    /// The largest it could be when it was read.
    edge: u32,
}

/// How large a picture has to be for this pane, or for the details pane.
fn edge_for(area: Option<Area>) -> u32 {
    let needed = area.map_or(0, |area| area.size.0.max(area.size.1));
    let largest = IMAGE_EDGES[IMAGE_EDGES.len() - 1];
    IMAGE_EDGES
        .into_iter()
        .find(|&edge| edge >= needed)
        .unwrap_or(largest)
}

impl Picture {
    /// Whether it was made smaller than this pane can use.
    fn too_small(&self, area: Option<Area>) -> bool {
        let size = self.image.size(0);
        let side = size.width.0.max(size.height.0) as u32;
        side >= self.edge && self.edge < edge_for(area)
    }

    /// Scales the picture for the pane. This takes a moment.
    fn mount(&self, area: Area) -> Option<shell_icons::Mounted> {
        let size = self.image.size(0);
        let pixels = RgbaImage::from_raw(
            size.width.0 as u32,
            size.height.0 as u32,
            self.image.as_bytes(0)?.to_vec(),
        )?;
        shell_icons::mount(&pixels, area.size, area.scale, self.treatment)
    }
}

enum Display {
    /// Nothing is selected.
    Empty,
    /// File Explorer leaves the pane bare for a file whose picture or handler
    /// has nothing to show.
    Blank,
    Sentence(SharedString),
    /// The file is marked as coming from the Internet.
    Untrusted,
    Image(Picture),
    /// The handler's window lies over the pane.
    Handler,
    /// The tab is hidden, or an operation needed the file.
    Suspended,
}

// RenderImage owns resources held by the atlas. Explicitly release old
// textures, with one budget across tabs, including very large photographs.
#[derive(Default)]
struct Pictures {
    items: VecDeque<(Entry, Picture)>,
    bytes: usize,
    /// Counts every use, so that a timer can tell whether there was one.
    uses: u64,
    tended: bool,
}
impl Global for Pictures {}
impl Pictures {
    fn find(&mut self, entry: &Entry) -> Option<Picture> {
        entry.modified?;
        let index = self
            .items
            .iter()
            .position(|(candidate, _)| same_item(candidate, entry))?;
        self.uses += 1;
        let cached = self.items.remove(index)?;
        let picture = cached.1.clone();
        self.items.push_back(cached);
        Some(picture)
    }
    fn store(entry: Entry, picture: Picture, cx: &mut App) {
        let cache = crate::window_cache::get::<Self>(cx);
        let bytes = |photo: &Picture| photo.image.as_bytes(0).map_or(0, <[u8]>::len);
        let mut retired = Vec::new();
        // A larger one of the same file takes its place.
        let kept = cache
            .items
            .iter()
            .position(|(old, _)| same_item(old, &entry));
        if let Some((_, old)) = kept.and_then(|index| cache.items.remove(index)) {
            cache.bytes -= bytes(&old);
            retired.push(old.image);
        }
        cache.uses += 1;
        cache.bytes += bytes(&picture);
        cache.items.push_back((entry, picture));
        while cache.items.len() > 8 || cache.bytes > CACHED_BYTES {
            let Some((_, old)) = cache.items.pop_front() else {
                break;
            };
            cache.bytes -= bytes(&old);
            retired.push(old.image);
        }
        let tend = !std::mem::replace(&mut cache.tended, true);
        let mut seen = cache.uses;
        for image in retired {
            cx.drop_image(image, None);
        }
        if tend {
            cx.spawn(async move |cx| {
                loop {
                    cx.background_executor().timer(CACHED_FOR).await;
                    let over = cx.update(|cx| {
                        if !cx.has_global::<Self>() {
                            // The last window has gone, and its pictures with it.
                            return true;
                        }
                        let cache = crate::window_cache::get::<Self>(cx);
                        if std::mem::replace(&mut seen, cache.uses) != cache.uses {
                            return false;
                        }
                        cache.tended = false;
                        Self::keep(1, cx);
                        true
                    });
                    if over {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    /// Lets go of all but the latest `count` pictures.
    fn keep(count: usize, cx: &mut App) {
        for image in crate::window_cache::get::<Self>(cx).retire(count) {
            cx.drop_image(image, None);
        }
    }

    /// Takes out all but the latest `count` pictures. One that a pane still holds stays: its
    /// window may draw it again from the atlas without asking for it.
    fn retire(&mut self, count: usize) -> Vec<Arc<RenderImage>> {
        let spare = self.items.len().saturating_sub(count);
        let mut retired = Vec::new();
        for (place, (entry, picture)) in std::mem::take(&mut self.items).into_iter().enumerate() {
            if place < spare && Arc::strong_count(&picture.image) == 1 {
                self.bytes -= picture.image.as_bytes(0).map_or(0, <[u8]>::len);
                retired.push(picture.image);
            } else {
                self.items.push_back((entry, picture));
            }
        }
        retired
    }
}

impl Preview {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        cx.on_release(|preview, _| preview.put_everything_away())
            .detach();
        let (news, heard) = async_channel::unbounded();
        let (focus, moved) = async_channel::unbounded();
        cx.spawn(async move |this, cx| {
            while let Ok(news) = heard.recv().await {
                if this
                    .update(cx, |preview, cx| preview.hear(news, cx))
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while moved.recv().await.is_ok() {
                if this
                    .update(cx, |preview, cx| preview.keyboard_left(cx))
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
        Self {
            entry: None,
            display: Display::Empty,
            generation: 0,
            cancel: None,
            rest: None,
            pictures: false,
            settled: false,
            trusted: None,
            width: 0.,
            area: None,
            mounted: None,
            mounting: None,
            hosted: Hosted {
                view: None,
                slots: Vec::new(),
                news,
                focus,
                side: None,
                next: None,
                ticket: 0,
                awaiting: None,
                showing: None,
            },
        }
    }

    pub(crate) fn loaded(&self, path: &Path) -> Option<&Picture> {
        if self.entry.as_ref()?.path != path {
            return None;
        }
        match &self.display {
            Display::Image(picture) => Some(picture),
            _ => None,
        }
    }

    /// Whether a picture of this file may still come.
    pub(crate) fn expects(&self, path: &Path) -> bool {
        let settled = self.settled && self.entry.as_ref().is_some_and(|entry| entry.path == path);
        !settled && shell::preview::known_pictured(path) != Some(false)
    }

    /// The pane's place in the window's keyboard order. The handler's window
    /// takes the keyboard while this has the focus.
    pub(crate) fn follow_focus(
        preview: &gpui::Entity<Self>,
        side: &FocusHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> [gpui::Subscription; 2] {
        preview.update(cx, |preview, cx| {
            preview.hosted.side = Some(side.clone());
            [
                cx.on_focus(side, window, |preview, _, _| {
                    let hosted = &preview.hosted;
                    if let Some(view) = &hosted.view
                        && !view.focused()
                        && let Some(slot) = hosted.shown()
                    {
                        slot.host.send(Command::Focus);
                    }
                }),
                cx.on_focus_out(side, window, |preview, _, _, _| {
                    if let Some(view) = &preview.hosted.view {
                        view.leave();
                    }
                }),
            ]
        })
    }

    /// The keyboard went to another window. When that is the handler's, the
    /// list loses the focus just as if the user had moved it to the pane.
    fn keyboard_left(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.hosted.view.as_ref().filter(|view| view.focused()) else {
            return;
        };
        if self.hosted.showing.is_none() {
            // Nobody asked a handler that is still loading to take it.
            view.leave();
            return;
        }
        let parent = view.parent();
        let Some(side) = self.hosted.side.clone() else {
            return;
        };
        cx.defer(move |cx| {
            let window = cx.windows().into_iter().find(|handle| {
                handle
                    .update(cx, |_, window, _| crate::owner_hwnd(window) == Some(parent))
                    .unwrap_or(false)
            });
            if let Some(window) = window {
                let _ = window.update(cx, |_, window, cx| window.focus(&side, cx));
            }
        });
    }

    fn stop(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Whether the pane was open until now.
    fn was_open(&self) -> bool {
        self.width > 0.
    }

    fn put_everything_away(&mut self) {
        self.stop();
        self.hosted.close();
    }

    /// A hidden tab keeps no handler, document or decoded picture. Photos share
    /// one bounded cache.
    pub(crate) fn suspend(&mut self, _: &mut Context<Self>) {
        if self.entry.is_none() || matches!(self.display, Display::Suspended) {
            return;
        }
        self.put_everything_away();
        self.display = Display::Suspended;
    }

    fn select(&mut self, entry: Option<&Entry>, cx: &mut Context<Self>) {
        self.stop();
        if entry.map(|entry| &entry.path) != self.entry.as_ref().map(|entry| &entry.path) {
            self.trusted = None;
        }
        self.entry = entry.cloned();
        self.settled = false;
        if matches!(self.display, Display::Suspended) {
            // It is being opened again now. The next frame would otherwise ask
            // for it once more, and so on without ever showing it.
            self.display = Display::Blank;
        }
        // A handler still at work on the file before is too late.
        self.hosted.next = None;
        self.hosted.awaiting = None;
        // Whatever is shown stays until the next file is ready, and through a
        // run of selections until the last one.
        let now = Instant::now();
        let moving = self.rest.replace(now + REST).is_some_and(|rest| now < rest);
        if !moving {
            self.load(cx);
            return;
        }
        let generation = self.generation;
        let timer = cx.background_executor().timer(REST);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |preview, cx| {
                if preview.generation == generation {
                    preview.load(cx);
                }
            });
        })
        .detach();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.entry.clone() else {
            self.show(Display::Empty, cx);
            return;
        };
        if entry.is_dir {
            self.show(Display::Sentence(tr(Words::NoPreview).into()), cx);
            return;
        }
        let cached = crate::window_cache::get::<Pictures>(cx).find(&entry);
        let generation = self.generation;
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        let asked = Asked {
            pictures: self.pictures,
            trusted: self.trusted.as_ref() == Some(&entry.path),
            area: self.area.filter(|_| !self.pictures),
        };
        self.clear_when_late(cx);
        let (send, plan) = oneshot::channel();
        let target = entry.clone();
        let started = thread::Builder::new()
            .name("rsexplorer-preview".into())
            .spawn(move || {
                let _ = send.send(decide(&target, asked, cached, &cancel));
            });
        if started.is_err() {
            self.show(Display::Blank, cx);
            return;
        }
        let limit = cx.background_executor().timer(PICTURE_LIMIT);
        cx.spawn(async move |this, cx| {
            let plan = within(plan, limit).await;
            let _ = this.update(cx, |preview, cx| {
                if preview.generation != generation {
                    return;
                }
                preview.cancel = None;
                match plan.unwrap_or(Plan::Blank) {
                    Plan::Blank => preview.show(Display::Blank, cx),
                    Plan::Nothing => {
                        preview.show(Display::Sentence(tr(Words::NoPreview).into()), cx)
                    }
                    Plan::Untrusted => preview.show(Display::Untrusted, cx),
                    Plan::Picture(picture, mounted) => {
                        if crate::window_cache::get::<Pictures>(cx)
                            .find(&entry)
                            .is_none_or(|kept| kept.edge < picture.edge)
                        {
                            Pictures::store(entry, picture.clone(), cx);
                        }
                        preview.hang(mounted.zip(asked.area), cx);
                        preview.show(Display::Image(picture), cx);
                    }
                    Plan::Handler(order) => {
                        preview.hosted.next = Some(order);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Replaces the picture on the pane, and its texture.
    fn hang(&mut self, mounted: Option<(shell_icons::Mounted, Area)>, cx: &mut App) {
        let next = mounted.map(|(mounted, area)| Mount {
            area,
            image: Arc::new(RenderImage::new([Frame::new(mounted.pixels)])),
            left: mounted.left,
            top: mounted.top,
        });
        if let Some(old) = std::mem::replace(&mut self.mounted, next) {
            // The window is out of reach while it draws.
            cx.defer(move |cx| cx.drop_image(old.image, None));
        }
    }

    /// Scales the picture again once the pane has another size. The old one
    /// stays until then.
    fn remount(&mut self, cx: &mut Context<Self>) {
        let (Display::Image(picture), Some(area)) = (&self.display, self.area) else {
            return;
        };
        if self.pictures
            || self.mounting.is_some()
            || self
                .mounted
                .as_ref()
                .is_some_and(|mount| mount.area == area)
        {
            return;
        }
        if picture.too_small(Some(area)) {
            // The pane has grown. Read the file again, once.
            if self.cancel.is_none() {
                self.load(cx);
            }
            return;
        }
        self.mounting = Some(area);
        let generation = self.generation;
        let picture = picture.clone();
        cx.spawn(async move |this, cx| {
            let mounted = crate::app::work::on_worker("rsexplorer-picture", move || {
                let _apartment = shell::Apartment::initialize().ok()?;
                picture.mount(area)
            })
            .await
            .ok()
            .flatten();
            let _ = this.update(cx, |preview, cx| {
                preview.mounting = None;
                if preview.generation == generation
                    && let Some(mounted) = mounted
                {
                    preview.hang(Some((mounted, area)), cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Nothing but a finished load may leave an old preview up for long.
    fn clear_when_late(&mut self, cx: &mut Context<Self>) {
        let generation = self.generation;
        let timer = cx.background_executor().timer(STALE);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |preview, cx| {
                let waiting = preview.cancel.is_some()
                    || preview.hosted.next.is_some()
                    || preview.hosted.awaiting.is_some();
                if preview.generation == generation && waiting {
                    preview.hosted.hide();
                    preview.hang(None, cx);
                    preview.display = Display::Blank;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Replaces the pane's content with something other than a handler's.
    fn show(&mut self, display: Display, cx: &mut Context<Self>) {
        self.hosted.next = None;
        self.hosted.unload();
        if !matches!(display, Display::Image(_)) {
            self.hang(None, cx);
        }
        self.display = display;
        self.settled = true;
        cx.notify();
    }

    fn hear(&mut self, News { host, event }: News, cx: &mut Context<Self>) {
        let hosted = &mut self.hosted;
        let Some(index) = hosted.slots.iter().position(|slot| slot.host.id == host) else {
            return;
        };
        let Some(event) = event else {
            // It crashed, or was ended because it took too long.
            let slot = hosted.slots.remove(index);
            let ours = Some(slot.ticket);
            if hosted.awaiting == ours && slot.working != ours {
                // An earlier file did that. This one has not been tried yet.
                hosted.awaiting = None;
                hosted.next = Some(slot.order);
                cx.notify();
            } else if hosted.awaiting == ours || hosted.showing == ours {
                self.show(Display::Sentence(tr(Words::PreviewFailed).into()), cx);
            }
            return;
        };
        let slot = &mut hosted.slots[index];
        let ticket = match event {
            Event::Shown(ticket) | Event::Blank(ticket) | Event::Failed(ticket, _) => ticket,
            Event::Unloaded(ticket) => {
                if hosted.showing == Some(ticket) {
                    // An operation needs the file. It is opened again after.
                    hosted.showing = None;
                    hosted.hide();
                    self.display = Display::Suspended;
                    cx.notify();
                }
                return;
            }
            Event::Key {
                number,
                message,
                wparam,
                lparam,
            } => {
                let window = hosted.view.as_ref().map(NativeView::parent);
                let window = window.filter(|_| {
                    hosted.showing == Some(slot.ticket) && shell::preview::wanted(message, wparam)
                });
                slot.host.send(Command::Taken(number, window.is_some()));
                if let Some(window) = window {
                    shell::preview::press(window, message, wparam, lparam);
                }
                return;
            }
            Event::Window(_) => return,
        };
        // It goes on with the newest file it was given in the meantime.
        slot.working = (slot.ticket != ticket).then_some(slot.ticket);
        let working = slot.working;
        if hosted.awaiting != Some(ticket) {
            // The user has gone on to another file.
            slot.host.send(Command::Unload(ticket));
            if let Some(ticket) = working {
                self.limit(ticket, cx);
            }
            return;
        }
        match event {
            Event::Shown(_) => {
                hosted.awaiting = None;
                hosted.showing = Some(ticket);
                for slot in &hosted.slots {
                    slot.host.reveal(slot.host.id == host);
                }
                if let Some(view) = &hosted.view {
                    view.show(true);
                }
                self.display = Display::Handler;
                self.tend(ticket, cx);
                cx.notify();
            }
            Event::Failed(_, failure) => {
                let name = (failure == Failure::Named)
                    .then(|| shell::preview::name(&slot.order.class))
                    .flatten();
                let sentence = match name {
                    Some(name) => trf(Words::PreviewHandlerError, &[&name]).into(),
                    None => tr(Words::PreviewFailed).into(),
                };
                self.show(Display::Sentence(sentence), cx);
            }
            _ => self.show(Display::Blank, cx),
        }
    }

    /// Starts what `load` decided on, now that there is a window to draw into.
    fn open(&mut self, window: &Window, paper: u32, cx: &mut Context<Self>) {
        let parent = crate::owner_hwnd(window);
        let hosted = &mut self.hosted;
        if let Some(view) = &hosted.view
            && Some(view.parent()) != parent
        {
            // The tab was moved to another window.
            let shown = hosted.showing.is_some() || hosted.awaiting.is_some();
            hosted.close();
            if shown {
                self.display = Display::Suspended;
            }
        }
        let Some(parent) = parent else {
            return;
        };
        let hosted = &mut self.hosted;
        if hosted.view.is_none() {
            if hosted.next.is_none() {
                return;
            }
            hosted.view = NativeView::new(parent, paper, hosted.focus.clone());
        }
        let Some(size) = hosted.view.as_ref().and_then(NativeView::size) else {
            return;
        };
        let Some(order) = hosted.next.take() else {
            return;
        };
        let ticket = hosted.request(order, size);
        self.limit(ticket, cx);
    }

    /// Looks after the handler for as long as its file is on show.
    fn tend(&mut self, ticket: u32, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TEND).await;
                let shown = this.update(cx, |preview, _| {
                    let shown = preview.hosted.shown().filter(|slot| slot.ticket == ticket);
                    shown.map(|slot| slot.host.tend()).is_some()
                });
                if !shown.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Ends the handler if it is still working on this file after a while. One
    /// that has yet to start on it gets the time when it does.
    fn limit(&mut self, ticket: u32, cx: &mut Context<Self>) {
        let timer = cx.background_executor().timer(HANDLER_LIMIT);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |preview, _| {
                for slot in &preview.hosted.slots {
                    if slot.working == Some(ticket) {
                        slot.host.kill();
                    }
                }
            });
        })
        .detach();
    }

    fn preview_anyway(&mut self, cx: &mut Context<Self>) {
        self.trusted = self.entry.as_ref().map(|entry| entry.path.clone());
        self.stop();
        self.load(cx);
    }
}

impl Hosted {
    fn shown(&self) -> Option<&Slot> {
        let ticket = self.showing?;
        self.slots.iter().find(|slot| slot.ticket == ticket)
    }

    fn request(&mut self, order: Order, size: (i32, i32)) -> u32 {
        self.ticket += 1;
        let ticket = self.ticket;
        // A busy handler takes the next file of its own type when it is done,
        // as in File Explorer. A file of another type doesn't wait for it.
        let index = self.slots.iter().position(|slot| {
            slot.host.low == order.low
                && (slot.working.is_none() || slot.order.class == order.class)
        });
        let index = index.unwrap_or_else(|| {
            if self.slots.len() >= MAX_HOSTS {
                self.slots.remove(0).host.kill();
            }
            let pane = self.view.as_ref().map_or(0, NativeView::handle);
            self.slots.push(Slot {
                host: Host::start(order.low, pane, self.news.clone()),
                order: order.clone(),
                ticket,
                working: None,
            });
            self.slots.len() - 1
        });
        // One file follows another of its type on the same paper. Before any
        // other the pane is bare, and nothing of the old one shows through.
        let follows = {
            let slot = &self.slots[index];
            self.showing == Some(slot.ticket) && slot.order.class == order.class
        };
        if !follows {
            self.hide();
            self.slots[index].host.reveal(false);
        }
        // Its own old file is put away by opening the next. Another's is not.
        if let Some(shown) = self.showing.take()
            && let Some(slot) = self.slots.iter().find(|slot| slot.ticket == shown)
            && slot.host.id != self.slots[index].host.id
        {
            slot.host.send(Command::Unload(shown));
        }
        let slot = &mut self.slots[index];
        slot.host.send(Command::Show {
            ticket,
            class: order.class,
            size,
            path: order.path.clone(),
            contents: order.contents.clone(),
        });
        slot.order = order;
        slot.ticket = ticket;
        slot.working.get_or_insert(ticket);
        self.awaiting = Some(ticket);
        ticket
    }

    fn hide(&self) {
        if let Some(view) = &self.view {
            view.show(false);
        }
    }

    /// Lets go of the file and keeps its handler for the next one.
    fn unload(&mut self) {
        self.hide();
        self.awaiting = None;
        if let Some(ticket) = self.showing.take()
            && let Some(slot) = self.slots.iter().find(|slot| slot.ticket == ticket)
        {
            slot.host.send(Command::Unload(ticket));
        }
    }

    fn close(&mut self) {
        self.hide();
        self.next = None;
        self.awaiting = None;
        self.showing = None;
        for slot in self.slots.drain(..) {
            // An idle process finishes by itself. Never wait for a busy one.
            if slot.working.is_some() {
                slot.host.kill();
            }
        }
        self.view = None;
    }
}

/// `busy` is whether an operation on files is running, which may need the one
/// that is shown.
pub(crate) fn sync(
    preview: &gpui::Entity<Preview>,
    entry: Option<&Entry>,
    side: Side,
    width: f32,
    busy: bool,
    cx: &mut App,
) {
    let entry = entry.filter(|item| {
        width > 0.
            && match side {
                Side::Preview => true,
                Side::Details => !item.is_dir,
                Side::Closed => false,
            }
    });
    let pictures = side == Side::Details;
    let current = preview.read(cx);
    let unchanged = match (current.entry.as_ref(), entry) {
        (Some(old), Some(new)) => same_item(old, new),
        (None, None) => true,
        _ => false,
    } && current.pictures == pictures;
    let resume = unchanged && matches!(current.display, Display::Suspended) && !busy;
    let closed = width <= 0. || side != Side::Preview;
    if unchanged && !resume && current.width == width && !(closed && current.hosted.view.is_some())
    {
        return;
    }
    if side == Side::Closed && current.was_open() {
        // The window is being drawn: its textures go after that.
        cx.defer(|cx| Pictures::keep(0, cx));
    }
    preview.update(cx, |preview, cx| {
        preview.width = width;
        preview.pictures = pictures;
        if closed {
            // Closing the pane ends its handlers. Opening it again starts afresh.
            preview.hosted.close();
            preview.rest = None;
        }
        if !unchanged || resume {
            preview.select(entry, cx);
        } else {
            cx.notify();
        }
    });
}

fn same_item(left: &Entry, right: &Entry) -> bool {
    left.path.as_os_str() == right.path.as_os_str()
        && left.is_dir == right.is_dir
        && left.size == right.size
        && left.modified == right.modified
}

impl Render for Preview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let paper = if theme.dark() {
            theme.window
        } else {
            theme.surface
        };
        self.open(window, paper, cx);
        self.remount(cx);
        let panel = div()
            .id("selection-preview")
            .role(Role::Pane)
            .aria_label(tr(Words::PreviewPane))
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(paper));
        let entity = cx.entity().downgrade();
        let pane = entity.clone();
        let measured = entity.clone();
        let known = self.area;
        let panel = panel.child(
            canvas(
                move |bounds, window, cx| {
                    let scale = window.scale_factor();
                    let edge = |value: gpui::Pixels| (f32::from(value) * scale).round() as i32;
                    let extent = |from, to| (edge(to) - edge(from)).max(0) as u32;
                    let area = Area {
                        size: (
                            extent(bounds.left(), bounds.right()),
                            extent(bounds.top(), bounds.bottom()),
                        ),
                        scale,
                    };
                    if known != Some(area) {
                        let _ = measured.update(cx, |preview, cx| {
                            preview.area = Some(area);
                            cx.notify();
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
        let panel = panel.children(self.hosted.view.as_ref().map(|view| {
            div()
                .absolute()
                .inset_0()
                .child(view.element(move |width, height, cx| {
                    let _ = entity.update(cx, |preview, cx| {
                        for slot in &preview.hosted.slots {
                            slot.host.send(Command::Resize(width, height));
                        }
                        if preview.hosted.next.is_some() {
                            cx.notify();
                        }
                    });
                }))
        }));
        let say = |text: &str| pane_message::sentence(text, self.width, theme, paper, window);
        match &self.display {
            Display::Empty => panel.child(say(tr(Words::SelectToPreview))),
            Display::Blank | Display::Handler | Display::Suspended => panel,
            Display::Sentence(text) => panel.child(say(text)),
            Display::Untrusted => panel.child(
                say(tr(Words::PreviewUnsafe)).relative().child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top_full()
                        .pt(pane_message::below(window.scale_factor()))
                        .flex()
                        .justify_center()
                        .child(crate::button::push(
                            "preview-anyway",
                            tr(Words::PreviewAnyway),
                            theme,
                            window,
                            cx,
                            move |_, _, cx| {
                                let _ = pane.update(cx, |preview, cx| preview.preview_anyway(cx));
                            },
                        )),
                ),
            ),
            Display::Image(_) => panel.children(self.mounted.as_ref().map(|mount| {
                let image = mount.image.clone();
                let (left, top) = (mount.left as f32, mount.top as f32);
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let scale = window.scale_factor();
                        let snap = |value: gpui::Pixels| (f32::from(value) * scale).round() / scale;
                        let pixels = image.size(0);
                        let place = gpui::Bounds::new(
                            gpui::point(
                                px(snap(bounds.left()) + left / scale),
                                px(snap(bounds.top()) + top / scale),
                            ),
                            gpui::size(
                                px(pixels.width.0 as f32 / scale),
                                px(pixels.height.0 as f32 / scale),
                            ),
                        );
                        let _ =
                            window.paint_image(bounds, place, Default::default(), image, 0, false);
                    },
                )
                .absolute()
                .inset_0()
            })),
        }
    }
}
pub(crate) fn is_photo(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| shell::content::picture_type(&ext.to_ascii_lowercase()))
}

enum Plan {
    Blank,
    Nothing,
    Untrusted,
    Picture(Picture, Option<shell_icons::Mounted>),
    Handler(Order),
}

#[derive(Clone, Copy)]
struct Asked {
    pictures: bool,
    trusted: bool,
    area: Option<Area>,
}

/// Runs away from the window: every step can touch a slow disk or the Shell.
fn decide(entry: &Entry, asked: Asked, cached: Option<Picture>, cancel: &AtomicBool) -> Plan {
    if !entry.path.is_absolute() {
        return Plan::Nothing;
    }
    // A file that is only online would be downloaded by reading it.
    if entry.archive().is_none()
        && !symlink_metadata(&entry.path).is_ok_and(|metadata| shell::content::readable(&metadata))
    {
        return Plan::Nothing;
    }
    let Ok(_apartment) = shell::Apartment::initialize() else {
        return Plan::Nothing;
    };
    let kind = if asked.pictures {
        if !shell::preview::pictured(&entry.path) {
            return Plan::Nothing;
        }
        Kind::Picture(Treatment::Bare)
    } else {
        shell::preview::kind(&entry.path)
    };
    if cancel.load(Ordering::Relaxed) {
        return Plan::Blank;
    }
    match kind {
        Kind::Nothing => Plan::Nothing,
        Kind::Handler {
            class,
            low,
            careful,
        } => {
            if careful && !asked.trusted && shell::preview::untrusted(&entry.path) {
                Plan::Untrusted
            } else {
                Plan::Handler(Order {
                    class,
                    low,
                    path: entry.path.clone(),
                    contents: entry
                        .archive()
                        .and_then(|_| shell::preview::unpacked(&entry.path, cancel)),
                })
            }
        }
        Kind::Picture(treatment) => {
            let cached = cached.filter(|picture| !picture.too_small(asked.area));
            let picture = cached.or_else(|| {
                let edge = edge_for(asked.area);
                let pixels = match decode_local(entry, edge, cancel) {
                    Some(pixels) => pixels,
                    None if cancel.load(Ordering::Relaxed) => return None,
                    None => thumbnail(&entry.path, edge)?,
                };
                Some(Picture {
                    image: Arc::new(RenderImage::new([Frame::new(pixels)])),
                    treatment,
                    edge,
                })
            });
            match picture {
                Some(mut picture) => {
                    // The details pane has the same picture, without a frame.
                    picture.treatment = treatment;
                    let mounted = asked.area.and_then(|area| picture.mount(area));
                    Plan::Picture(picture, mounted)
                }
                None => Plan::Blank,
            }
        }
    }
}
async fn within<T>(result: oneshot::Receiver<T>, limit: impl Future<Output = ()>) -> Option<T> {
    use std::{pin::pin, task::Poll};
    let (mut result, mut limit) = (pin!(result), pin!(limit));
    std::future::poll_fn(|cx| {
        if let Poll::Ready(result) = result.as_mut().poll(cx) {
            return Poll::Ready(result.ok());
        }
        limit.as_mut().poll(cx).map(|()| None)
    })
    .await
}

fn matches_snapshot(entry: &Entry, metadata: &std::fs::Metadata) -> bool {
    shell::content::readable(metadata)
        && metadata.is_dir() == entry.is_dir
        && entry.size.is_none_or(|size| size == metadata.len())
        && entry
            .modified
            .is_none_or(|time| metadata.modified().ok() == Some(time))
}

fn decode_local(entry: &Entry, edge: u32, cancel: &AtomicBool) -> Option<RgbaImage> {
    if entry.is_dir || entry.size.is_some_and(|size| size > MAX_FILE_BYTES) {
        return None;
    }
    let format = ImageFormat::from_path(&entry.path).ok()?;
    if !matches!(
        format,
        ImageFormat::Png
            | ImageFormat::Jpeg
            | ImageFormat::Gif
            | ImageFormat::WebP
            | ImageFormat::Bmp
            | ImageFormat::Ico
            | ImageFormat::Tiff
    ) {
        return None;
    }
    let metadata = symlink_metadata(&entry.path).ok()?;
    if !matches_snapshot(entry, &metadata) || metadata.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    let mut file = shell::content::open(&entry.path, &metadata)?.take(MAX_FILE_BYTES + 1);
    let mut chunk = [0; 64 * 1024];
    while !cancel.load(Ordering::Relaxed) {
        let read = file.read(&mut chunk).ok()?;
        if read == 0 {
            return decode_image(bytes, format, edge, cancel);
        }
        bytes.extend_from_slice(&chunk[..read]);
        if bytes.len() as u64 > MAX_FILE_BYTES {
            break;
        }
    }
    None
}

fn decode_image(
    bytes: Vec<u8>,
    format: ImageFormat,
    edge: u32,
    cancel: &AtomicBool,
) -> Option<RgbaImage> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_INPUT_EDGE);
    limits.max_image_height = Some(MAX_INPUT_EDGE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    // The byte cap supplements per-codec limits, including those with best-effort alloc limits.
    if decoder.total_bytes() > MAX_DECODE_BYTES || cancel.load(Ordering::Relaxed) {
        return None;
    }
    let orientation = decoder.orientation().ok()?;
    let decoded = DynamicImage::from_decoder(decoder).ok()?;
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let mut decoded = decoded;
    decoded.apply_orientation(orientation);
    let reduced = if decoded.width().max(decoded.height()) > edge {
        decoded.thumbnail(edge, edge)
    } else {
        decoded
    };
    let mut pixels = reduced.into_rgba8();
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(pixels)
}

/// The Shell's own picture of a file: a frame of a video, or a photo in a
/// format that only Windows can read.
fn thumbnail(path: &Path, edge: u32) -> Option<RgbaImage> {
    let wide = shell::shell_path(path).ok()?;
    // The path is terminated and outlives the call.
    let bitmap = unsafe {
        let item: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        item.GetImage(
            SIZE {
                cx: edge as i32,
                cy: edge as i32,
            },
            SIIGBF_THUMBNAILONLY,
        )
        .ok()?
    };
    copy_bitmap(&Bitmap(bitmap), edge)
}
struct Bitmap(HBITMAP);
impl Drop for Bitmap {
    fn drop(&mut self) {
        // GetImage transfers bitmap ownership to the caller.
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}

struct MemoryDc(HDC);
impl Drop for MemoryDc {
    fn drop(&mut self) {
        // Paired with this thread's successful CreateCompatibleDC call.
        let _ = unsafe { DeleteDC(self.0) };
    }
}

fn copy_bitmap(bitmap: &Bitmap, edge: u32) -> Option<RgbaImage> {
    let mut source = BITMAP::default();
    let object_size = size_of::<BITMAP>() as i32;
    // GetObjectW writes at most object_size bytes into source.
    if unsafe {
        GetObjectW(
            bitmap.0.into(),
            object_size,
            Some((&mut source as *mut BITMAP).cast()),
        )
    } != object_size
    {
        return None;
    }
    let width = u32::try_from(source.bmWidth).ok()?;
    let height = source.bmHeight.unsigned_abs();
    if width == 0 || height == 0 || width > edge || height > edge {
        return None;
    }
    // An unselected memory DC is sufficient to make a top-down copy of the bitmap.
    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.is_invalid() {
        return None;
    }
    let dc = MemoryDc(dc);
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bytes = vec![0u8; width as usize * height as usize * 4];
    // A 32-bit DIB has no extra scanline padding. The buffer fits every line.
    let lines = unsafe {
        GetDIBits(
            dc.0,
            bitmap.0,
            0,
            height,
            Some(bytes.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        )
    };
    if lines != height as i32 {
        return None;
    }
    // GDI can return an unused alpha channel. Shell thumbnail alpha, when
    // present, is premultiplied and GPUI expects straight BGRA for display.
    let has_alpha =
        source.bmBitsPixel == 32 && bytes.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0);
    for pixel in bytes.as_chunks_mut::<4>().0 {
        if !has_alpha {
            pixel[3] = 255;
        } else if let alpha @ 1..=254 = u16::from(pixel[3]) {
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    RgbaImage::from_raw(width, height, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_limits_the_texture() {
        let mut bytes = Cursor::new(Vec::new());
        RgbaImage::new(1440, 180)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        let visible = decode_image(
            bytes.into_inner(),
            ImageFormat::Png,
            1280,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(visible.dimensions(), (1280, 160));
    }

    #[test]
    fn a_picture_on_show_is_not_let_go() {
        let mut cache = Pictures::default();
        for name in ["one", "two", "three", "four"] {
            let entry = Entry::new(crate::listing::Record {
                details: crate::listing::Details::Label(name.into()),
                path: name.into(),
                kind: "".into(),
                suffix: Default::default(),
                is_dir: false,
                size: None,
                modified: None,
                sync: None,
            });
            let picture = Picture {
                image: Arc::new(RenderImage::new([Frame::new(RgbaImage::new(8, 8))])),
                treatment: Treatment::Photo,
                edge: 1024,
            };
            cache.bytes += 8 * 8 * 4;
            cache.items.push_back((entry, picture));
        }
        let names = |cache: &Pictures| {
            let paths = cache.items.iter().map(|(entry, _)| entry.path.clone());
            paths.collect::<Vec<_>>()
        };
        // Another window shows the second.
        let shown = cache.items[1].1.clone();
        assert_eq!(cache.retire(1).len(), 2);
        assert_eq!(names(&cache), [Path::new("two"), Path::new("four")]);
        assert_eq!(cache.bytes, 2 * 8 * 8 * 4);
        drop(shown);
        assert_eq!(cache.retire(0).len(), 2);
        assert!(cache.items.is_empty() && cache.bytes == 0);
    }

    #[test]
    fn a_picture_is_read_large_enough_for_its_pane() {
        let area = |width, height| {
            Some(Area {
                size: (width, height),
                scale: 1.,
            })
        };
        assert_eq!(edge_for(None), 1024);
        assert_eq!(edge_for(area(407, 732)), 1024);
        assert_eq!(edge_for(area(814, 1465)), 2048);
        assert_eq!(edge_for(area(9000, 1)), 2560);
        let picture = |side: u32, edge: u32| Picture {
            image: Arc::new(RenderImage::new([Frame::new(RgbaImage::new(side, 1))])),
            treatment: Treatment::Photo,
            edge,
        };
        // One that was made smaller is read again, but never a small one.
        assert!(picture(1024, 1024).too_small(area(814, 1465)));
        assert!(!picture(900, 1024).too_small(area(814, 1465)));
        assert!(!picture(2048, 2048).too_small(area(814, 1465)));
        assert!(!picture(2560, 2560).too_small(area(9000, 1)));
    }
}
