//! Several paths can resolve to one bitmap. Keep immutable source identity
//! separate from texture ownership: thumbnails can change independently,
//! while identical pixels only need a single decoded image and atlas entry.
use super::disk;
use super::program::{self, local_file, small_file};
use super::{
    Artwork, Frame, IWICImagingFactory, IconKey, IconSize, Image, KNOWN_FOLDER, RESOURCE,
    RenderImage, RgbaImage, load_place, load_type, system_icon_index, system_list_icon,
};
use crate::shell::content;
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, Mutex, Weak},
};

#[derive(Default)]
pub(super) struct Pool {
    // No strong references: the UI cache controls the actual byte budget.
    images: Mutex<HashMap<u64, Weak<RenderImage>>>,
}

impl Pool {
    pub(super) fn trim(&self) {
        self.images
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|_, image| image.strong_count() != 0);
    }

    fn signature(pixels: &RgbaImage) -> u64 {
        let mut hash = DefaultHasher::new();
        pixels.dimensions().hash(&mut hash);
        let bytes = pixels.as_raw();
        // This only chooses an equality candidate. Hashing every byte of
        // a large photo doubles the traffic on cache hits. Always compare
        // the complete buffers below, even when every sample matched.
        if bytes.len() <= 16 * 1024 {
            bytes.hash(&mut hash);
        } else {
            for stripe in bytes.chunks(bytes.len().div_ceil(16)) {
                hash.write(&stripe[..stripe.len().min(128)]);
            }
        }
        hash.finish()
    }

    pub(super) fn intern(&self, pixels: RgbaImage, on_new: impl FnOnce(&Image)) -> Image {
        let key = Self::signature(&pixels);
        // The first screen and later scrolling share the same weak index.
        // Neither the Shell call nor cache writes run under this lock.
        let mut images = self
            .images
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(image) = images.get(&key).and_then(Weak::upgrade) {
            let size = image.size(0);
            if (size.width.0 as u32, size.height.0 as u32) == pixels.dimensions()
                && image.as_bytes(0) == Some(pixels.as_raw().as_slice())
            {
                return image;
            }
        }
        let image = Arc::new(RenderImage::new([Frame::new(pixels)]));
        images.insert(key, Arc::downgrade(&image));
        drop(images);
        on_new(&image);
        image
    }
}

/// Only skip the thumbnail request when a local, ordinary directory is known
/// to have nothing to compose. A custom Shell icon still comes from the Shell.
/// Never probe the contents of a network folder, link or cloud placeholder.
fn plain_empty_folder(key: &IconKey) -> bool {
    use std::{fs, os::windows::fs::MetadataExt, path::Path};
    use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SYSTEM};
    if !key.folder || key.artwork == Artwork::Gallery {
        return false;
    }
    let Some(path) = key.thumb.as_deref().map(Path::new) else {
        return false;
    };
    if path.parent().is_none() || !content::local_drive(path) {
        return false;
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.is_dir()
        || !content::readable(&meta)
        || meta.file_attributes() & (FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_SYSTEM).0 != 0
    {
        return false;
    }
    fs::read_dir(path).is_ok_and(|mut children| children.next().is_none())
}

/// Shell image-list indices can be reused inside one fetch. Never treat
/// them as durable identities across directory changes or Shell sessions.
#[derive(Default)]
pub(super) struct Batch<'a> {
    frames: HashMap<(IconSize, i32), Image>,
    resolved: HashMap<&'a IconKey, Image>,
}

struct Job<'a> {
    key: &'a IconKey,
    path: &'a std::path::Path,
    cache: Option<disk::frames::FrameKey>,
    pixels: Option<RgbaImage>,
}

impl<'a> Batch<'a> {
    /// Each participant keeps its own apartment, factory and Shell handles.
    /// Only the finished pixels leave the worker. Never parallelize access
    /// to a provider, a remote path or a speculative thumbnail.
    pub(super) fn visible(
        keys: &'a [IconKey],
        factory: &IWICImagingFactory,
        pool: &Pool,
        pending: &mut disk::Batch,
    ) -> Self {
        use std::thread;

        const MIN_FILES: usize = 6;
        let mut jobs = keys
            .iter()
            .filter_map(|key| {
                let path = small_file(key)?;
                let meta = local_file(path)?;
                let cache = meta
                    .modified()
                    .ok()
                    .and_then(|when| disk::frames::FrameKey::new(key, when, meta.len()));
                Some(Job {
                    key,
                    path,
                    cache,
                    pixels: None,
                })
            })
            .collect::<Vec<_>>();
        if jobs.is_empty() {
            return Self::default();
        }
        let resolve = |part: &mut [Job], factory: &IWICImagingFactory| {
            for job in part {
                job.pixels = program::frame(job.key, job.path, factory);
            }
        };
        let parallel = if jobs.len() >= MIN_FILES {
            thread::available_parallelism().map_or(1, |n| n.get().min(4))
        } else {
            1
        };
        if parallel == 1 {
            resolve(&mut jobs, factory);
        } else {
            thread::scope(|scope| {
                let width = jobs.len().div_ceil(parallel);
                let (first, rest) = jobs.split_at_mut(width);
                for part in rest.chunks_mut(width) {
                    let _ = thread::Builder::new()
                        .name("rsexplorer-file-icons".into())
                        .spawn_scoped(scope, move || {
                            if let Ok(_apartment) = crate::shell::Apartment::initialize()
                                && let Some(factory) = super::imaging_factory()
                            {
                                resolve(part, &factory);
                            }
                        });
                }
                resolve(first, factory);
            });
        }
        let resolved = jobs
            .into_iter()
            .filter_map(|job| {
                let image = pool.intern(job.pixels?, |_| {});
                if let Some(file) = job.cache {
                    pending.save_frame(file, &image);
                }
                Some((job.key, image))
            })
            .collect();
        Self {
            resolved,
            ..Self::default()
        }
    }

    pub(super) fn lookup(
        &mut self,
        key: &IconKey,
        factory: &IWICImagingFactory,
        pool: &Pool,
    ) -> Option<Image> {
        if key.artwork == Artwork::Gallery {
            return None;
        }
        let standard = key.thumb.is_none() && key.size.frame();
        if standard
            && let Some(name) = key.place.as_deref()
            && name
                .to_str()
                .is_some_and(|s| s.starts_with(RESOURCE) || s.starts_with(KNOWN_FOLDER))
        {
            return load_place(name, key.size, factory).map(|p| pool.intern(p, |_| {}));
        }
        if !standard && !plain_empty_folder(key) {
            return None;
        }
        if let Some(image) = self.resolved.remove(key) {
            return Some(image);
        }
        let index = system_icon_index(key)?;
        let alias = (key.size, index);
        if let Some(image) = self.frames.get(&alias) {
            return Some(image.clone());
        }
        // An empty folder can use the same stock frame as the system
        // list when its Shell index agrees. A nonempty folder keeps its
        // composed thumbnail, even at the same requested size.
        let pixels = if key.size.frame() {
            super::small::at_scale(key, index, factory)
                .or_else(|| system_list_icon(index, key.size, factory))
                .or_else(|| load_type(key, factory))?
        } else {
            load_place(key.place.as_deref()?, key.size, factory)?
        };
        let image = pool.intern(pixels, |_| {});
        self.frames.insert(alias, image.clone());
        Some(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn visible_index_batch_uses_only_fixed_drive_icon_sources() {
        use std::path::Path;
        let file = |path: &str| IconKey::for_path(Path::new(path), false, None, 16., 1.);
        let root = std::env::current_exe().unwrap();
        let dir = root.parent().unwrap();
        for ext in ["LNK", "exe", "ico"] {
            let path = dir.join("sample").with_extension(ext);
            let key = IconKey::for_path(&path, false, None, 16., 1.);
            assert_eq!(small_file(&key), Some(path.as_path()));
            let mut thumbnail = key.clone();
            thumbnail.thumb = Some(path.clone().into_os_string());
            assert!(small_file(&thumbnail).is_none());
            assert!(small_file(&IconKey::for_path(&path, true, None, 16., 1.)).is_none());
        }
        for path in [
            r"\\server\share\item.lnk",
            "relative.exe",
            "notes.txt",
            r"C:\photo.jpg",
        ] {
            assert!(
                small_file(&file(path)).and_then(local_file).is_none(),
                "{path}"
            );
        }
        assert!(local_file(std::path::Path::new("relative.exe")).is_none());
    }

    #[test]
    fn a_sample_collision_cannot_substitute_one_preview_for_another() {
        let pool = Pool::default();
        let image = RgbaImage::new(192, 192);
        let mut changed = image.clone();
        changed.get_pixel_mut(120, 5)[0] = 17;
        assert_eq!(Pool::signature(&image), Pool::signature(&changed));
        let a = pool.intern(image, |_| {});
        let b = pool.intern(changed, |_| {});
        assert!(!Arc::ptr_eq(&a, &b));
        assert_ne!(a.as_bytes(0), b.as_bytes(0));
    }

    #[test]
    fn parallel_decoders_use_one_live_frame() {
        let pool = Pool::default();
        let written = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            let decode = || {
                pool.intern(RgbaImage::new(192, 192), |_| {
                    written.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                })
            };
            let one = scope.spawn(decode);
            let two = scope.spawn(decode);
            let three = decode();
            assert!(Arc::ptr_eq(&one.join().unwrap(), &three));
            assert!(Arc::ptr_eq(&two.join().unwrap(), &three));
            assert_eq!(written.load(std::sync::atomic::Ordering::Relaxed), 1);
        });
    }

    #[test]
    fn identical_frames_are_written_and_uploaded_once() {
        let pool = Pool::default();
        let pixel = || RgbaImage::new(32, 32);
        let a = pool.intern(pixel(), |_| {});
        let b = pool.intern(pixel(), |_| panic!("duplicate disk write"));
        assert!(Arc::ptr_eq(&a, &b));
        let c = pool.intern(RgbaImage::new(16, 64), |_| {});
        assert!(!Arc::ptr_eq(&a, &c));
        drop((a, b, c));
        pool.trim();
        assert!(pool.images.lock().unwrap().is_empty());
    }
}
