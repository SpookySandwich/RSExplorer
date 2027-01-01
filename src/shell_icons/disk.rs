//! Disposable, per-user icon cache. Decode on the Shell worker, then post
//! completed pixels to a bounded writer. No thumbnail depends on writeback.
pub(super) mod frames;
use super::{Artwork, IconKey, Image, MAX_PICTURE_EDGE, RgbaImage, stamp};
use crate::{cache, shell::content};
use std::{
    collections::HashMap,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Condvar, Mutex},
    thread,
    time::Duration,
};

const MAX_FILES: usize = 600;
const MAX_DISK: u64 = 64 * 1024 * 1024;
const MAX_BATCH: usize = super::VISIBLE_BYTES;
const TRAILER: usize = 8;

// SystemTime and the raster recipe belong to the identity of a file icon,
// even if the Shell uses its own icon instead of a content thumbnail.
// Check the revision once, before decoding. A concurrent replacement
// cannot cause old pixels to be written under the new file's revision.
fn name(key: &IconKey) -> Option<String> {
    name_with(key, |path| {
        if !content::local_drive(path) {
            return None;
        }
        let meta = fs::symlink_metadata(path).ok()?;
        if !content::readable(&meta) {
            return None;
        }
        Some((meta.modified().ok()?, meta.len()))
    })
}

fn name_with(
    key: &IconKey,
    revision: impl FnOnce(&Path) -> Option<(std::time::SystemTime, u64)>,
) -> Option<String> {
    // A namespace name cannot say whether the Recycle Bin is empty.
    if key.size.small() || key.recycle_bin() || frames::FrameKey::association(key).is_some() {
        return None;
    }
    if key.thumb.is_some()
        && !key.folder
        && key.artwork != Artwork::Gallery
        && !content::picture_type(&key.extension)
    {
        return None;
    }
    if key.extension.eq_ignore_ascii_case("lnk") || key.extension.eq_ignore_ascii_case("url") {
        return None;
    }
    let mut hash = DefaultHasher::new();
    "image-v7".hash(&mut hash);
    if key.thumb.is_some() && !key.folder && key.artwork != Artwork::Gallery {
        "wic-picture-v3".hash(&mut hash);
    }
    if super::program::application(key) || (key.place.is_some() && key.size.pixels() > 64) {
        "item-frame-v2".hash(&mut hash);
    }
    if key.raster_size().frame() {
        "native-frames".hash(&mut hash);
    }
    if key
        .place
        .as_deref()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.starts_with(super::KNOWN_FOLDER))
    {
        "native-margins".hash(&mut hash);
    }
    stamp().hash(&mut hash);
    key.hash(&mut hash);
    if let Some(name) = key.thumb.as_deref().or(key.place.as_deref()) {
        let path = Path::new(name);
        if path.is_absolute() {
            let (time, length) = revision(path)?;
            if key.modified.is_some_and(|when| time != when) {
                return None;
            }
            time.hash(&mut hash);
            length.hash(&mut hash);
        }
    }
    Some(format!("{:016x}.img", hash.finish()))
}

pub(super) struct File(PathBuf);
impl File {
    pub(super) fn for_key(key: &IconKey) -> Option<Self> {
        let name = name(key)?;
        Some(Self(cache::directory()?.join("icons").join(name)))
    }

    /// Only for ordinary local pictures approved by IconKey::ahead.
    pub(super) fn for_picture(key: &IconKey, entry: &crate::listing::Entry) -> Option<Self> {
        let name = name_with(key, |path| {
            if path != entry.path || key.modified.is_none() {
                return None;
            }
            Some((entry.modified?, entry.size?))
        })?;
        Some(Self(cache::directory()?.join("icons").join(name)))
    }

    pub(super) fn read(&self) -> Option<RgbaImage> {
        let mut bytes = cache::read(&self.0)?;
        let size = bytes.len().checked_sub(TRAILER)?;
        let dimension =
            |offset: usize| u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
        let (width, height) = (dimension(size), dimension(size + 4));
        if width == 0
            || height == 0
            || width > MAX_PICTURE_EDGE
            || height > MAX_PICTURE_EDGE
            || size != width as usize * height as usize * 4
        {
            return None;
        }
        bytes.truncate(size);
        RgbaImage::from_raw(width, height, bytes)
    }
}

#[derive(Default)]
pub(super) struct Batch {
    files: Vec<(File, Image)>,
    frames: HashMap<frames::Frames, Vec<(u64, Image)>>,
    bytes: usize,
}

impl Batch {
    fn count(&self) -> usize {
        self.files.len() + self.frames.len()
    }

    pub(super) fn save_frame(&mut self, key: frames::FrameKey, image: &Image) {
        let Some(data) = image.as_bytes(0) else {
            return;
        };
        let size = data.len() + 8;
        if self.bytes + size <= MAX_BATCH {
            self.frames
                .entry(key.frames)
                .or_default()
                .push((key.id, image.clone()));
            self.bytes += size;
        }
    }

    pub(super) fn push(&mut self, file: File, image: &Image) {
        let Some(data) = image.as_bytes(0) else {
            return;
        };
        let size = data.len() + TRAILER;
        if self.bytes + size > MAX_BATCH {
            return;
        }
        // The renderer already owns these immutable pixels. Hold a reference
        // while the writer drains its bounded queue, never a second bitmap.
        self.files.push((file, image.clone()));
        self.bytes += size;
    }

    fn write(self) {
        let Some(parent) = cache::directory() else {
            return;
        };
        if fs::create_dir_all(parent.join("icons")).is_err() {
            return;
        }
        for (frames, images) in self.frames {
            frames.write(images);
        }
        for (file, image) in self.files {
            let Some(bytes) = image.as_bytes(0) else {
                continue;
            };
            let size = image.size(0);
            let mut footer = [0; TRAILER];
            footer[..4].copy_from_slice(&(size.width.0 as u32).to_le_bytes());
            footer[4..].copy_from_slice(&(size.height.0 as u32).to_le_bytes());
            cache::write_raster(&file.0, bytes, &footer);
        }
    }

    // The queue has a byte budget, not a batch count. Several decoders
    // may finish different parts of the same screen together. Combine
    // their references and serialize updates to each frame table.
    fn combine(&mut self, other: Self) {
        if self.bytes + other.bytes > MAX_BATCH {
            return;
        }
        if self.bytes == 0 {
            *self = other;
            return;
        }
        self.bytes += other.bytes;
        self.files.extend(other.files);
        for (table, rows) in other.frames {
            self.frames.entry(table).or_default().extend(rows);
        }
    }

    pub(super) fn submit(self) {
        if self.count() == 0 {
            return;
        }
        let Ok(mut queue) = QUEUED.lock() else { return };
        if let Some(pending) = &mut *queue {
            pending.combine(self);
            READY.notify_one();
            return;
        }
        if thread::Builder::new()
            .name("rsexplorer-icon-cache".into())
            .spawn(write_pending)
            .is_ok()
        {
            *queue = Some(self);
        }
    }
}

/// The decoders finish independently. Collect their references up to
/// the first frame, then let any stragglers join the regular writer.
/// No pixel copy or filesystem operation runs under this lock.
pub(super) struct AfterFrame(Mutex<Option<Batch>>);

impl AfterFrame {
    pub(super) fn new() -> Self {
        Self(Mutex::new(Some(Batch::default())))
    }

    pub(super) fn queue(&self, batch: Batch) {
        if let Ok(mut queued) = self.0.lock()
            && let Some(pending) = queued.as_mut()
        {
            pending.combine(batch);
            return;
        }
        batch.submit();
    }

    fn take(&self) -> Option<Batch> {
        self.0.lock().ok()?.take()
    }
    pub(super) fn flush(&self) {
        if let Some(batch) = self.take() {
            batch.submit();
        }
    }
}

// None means a writer must be started. Some(empty) means it is busy or
// waiting. Transfer the queue under the lock, but do all I/O outside it.
static QUEUED: Mutex<Option<Batch>> = Mutex::new(None);
static READY: Condvar = Condvar::new();

fn next_batch() -> Option<Batch> {
    let queue = QUEUED.lock().ok()?;
    let (mut queue, _) = READY
        .wait_timeout_while(queue, Duration::from_millis(850), |value| {
            value.as_ref().is_some_and(|batch| batch.count() == 0)
        })
        .ok()?;
    let batch = std::mem::take(queue.as_mut()?);
    if batch.count() == 0 {
        *queue = None;
        None
    } else {
        Some(batch)
    }
}

fn write_pending() {
    let mut dirty = 0;
    while let Some(batch) = next_batch() {
        dirty += batch.count();
        batch.write();
        if dirty >= 96 {
            prune();
            dirty = 0;
        }
    }
    if dirty > 0 {
        prune();
    }
}

fn ours(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "img")
        && path
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|stem| stem.len() == 16 && stem.bytes().all(|c| c.is_ascii_hexdigit()))
}

fn prune() {
    let Some(folder) = cache::directory().map(|p| p.join("icons")) else {
        return;
    };
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let mut files = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !ours(&path) {
                return None;
            }
            let meta = entry.metadata().ok()?;
            if !meta.is_file() || !content::readable(&meta) {
                return None;
            }
            Some((meta.modified().ok()?, path, meta.len()))
        })
        .collect::<Vec<_>>();
    let mut bytes = files.iter().map(|file| file.2).sum::<u64>();
    let mut count = files.len();
    if count <= MAX_FILES && bytes <= MAX_DISK {
        return;
    }
    files.sort_unstable();
    for (_, path, size) in files {
        if count <= MAX_FILES && bytes <= MAX_DISK {
            break;
        }
        if fs::remove_file(path).is_ok() {
            bytes -= size;
            count -= 1;
        }
    }
}
