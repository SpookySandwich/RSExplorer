//! One read per pixel size for file associations and one per folder for shortcuts.
//! Records contain only a revision hash and fixed-size BGRA pixels. Every
//! restored frame is rechecked on the visible-item queue, even on a hit.
use super::{Artwork, IconKey, Image, RgbaImage, cache, stamp};
use crate::shell_icons::{program, queue};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    time::SystemTime,
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::shell_icons) struct Frames {
    name: u64,
    edge: u32,
}

pub(in crate::shell_icons) struct FrameKey {
    pub(super) frames: Frames,
    pub(super) id: u64,
}

impl FrameKey {
    /// Windows resolves these by a synthetic name with USEFILEATTRIBUTES.
    /// They can be reused across directories. Per-item frames, overlays
    /// and previews must never be returned for another file of that type.
    pub(in crate::shell_icons) fn association(key: &IconKey) -> Option<Self> {
        if key.folder
            || key.place.is_some()
            || key.thumb.is_some()
            || key.artwork != Artwork::Caption
            || key.extension.is_empty()
            || key.size.pixels() > 64
        {
            return None;
        }
        let mut hash = DefaultHasher::new();
        ("type-icons-v1", stamp(), key.size).hash(&mut hash);
        let frames = Frames {
            name: hash.finish(),
            edge: key.size.pixels(),
        };
        let mut hash = DefaultHasher::new();
        key.extension.hash(&mut hash);
        Some(Self {
            frames,
            id: hash.finish(),
        })
    }

    pub(in crate::shell_icons) fn new(
        key: &IconKey,
        modified: SystemTime,
        size: u64,
    ) -> Option<Self> {
        let path = program::small_file(key)?;
        if !path.is_absolute() || key.modified? != modified || key.size.pixels() > 64 {
            return None;
        }
        let mut hash = DefaultHasher::new();
        ("folder-icons-v1", stamp(), path.parent()?, key.size).hash(&mut hash);
        let frames = Frames {
            name: hash.finish(),
            edge: key.size.pixels(),
        };
        let mut hash = DefaultHasher::new();
        (key, size).hash(&mut hash);
        Some(Self {
            frames,
            id: hash.finish(),
        })
    }
}

impl Frames {
    fn path(self) -> Option<PathBuf> {
        Some(
            cache::directory()?
                .join("icons")
                .join(format!("{:016x}.img", self.name)),
        )
    }

    fn stride(self) -> usize {
        8 + 4 * (self.edge as usize).pow(2)
    }

    fn read(self) -> Vec<u8> {
        let Some(path) = self.path() else {
            return Vec::new();
        };
        cache::read(&path)
            .filter(|data| {
                data.len() <= self.stride() * queue::AHEAD
                    && data.len().is_multiple_of(self.stride())
            })
            .unwrap_or_default()
    }

    fn find(self, data: &[u8], id: u64) -> Option<&[u8]> {
        let name = id.to_le_bytes();
        data.chunks_exact(self.stride())
            .find(|item| item[..8] == name)
            .map(|item| &item[8..])
    }

    pub(super) fn write(self, images: Vec<(u64, Image)>) {
        let Some(path) = self.path() else { return };
        let old = self.read();
        if images
            .iter()
            .all(|(id, image)| self.find(&old, *id) == image.as_bytes(0))
        {
            return;
        }
        // Give the most recently observed items priority. Keep records
        // from earlier viewport batches up to the same bounded horizon.
        let stride = self.stride();
        let limit = stride * queue::AHEAD;
        let mut data = Vec::with_capacity((old.len() + images.len() * stride).min(limit));
        for (id, image) in &images {
            if let Some(bytes) = image.as_bytes(0)
                && bytes.len() + 8 == stride
                && data.len() < limit
            {
                data.extend_from_slice(&id.to_le_bytes());
                data.extend_from_slice(bytes);
            }
        }
        for item in old.chunks_exact(stride) {
            if data.len() == limit {
                break;
            }
            if !images.iter().any(|(id, _)| item[..8] == id.to_le_bytes()) {
                data.extend_from_slice(item);
            }
        }
        cache::replace(&path, &data);
    }
}

#[derive(Default)]
pub(in crate::shell_icons) struct Reader(Option<(Frames, Vec<u8>)>);

impl Reader {
    pub(in crate::shell_icons) fn loaded(&self) -> bool {
        self.0.is_some()
    }

    pub(in crate::shell_icons) fn for_size(&mut self, size: crate::shell_icons::IconSize) {
        if self
            .0
            .as_ref()
            .is_some_and(|(frames, _)| frames.edge != size.pixels())
        {
            self.0 = None;
        }
    }

    pub(in crate::shell_icons) fn find(&mut self, key: FrameKey) -> Option<&[u8]> {
        let (frames, data) = self
            .0
            .get_or_insert_with(|| (key.frames, key.frames.read()));
        if *frames != key.frames {
            return None;
        }
        frames.find(data, key.id)
    }

    pub(in crate::shell_icons) fn get(&mut self, key: FrameKey) -> Option<RgbaImage> {
        let edge = key.frames.edge;
        RgbaImage::from_raw(edge, edge, self.find(key)?.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell_icons::IconSize;
    use std::{ffi::OsStr, path::Path};

    #[test]
    fn associations_share_one_read_per_scale_and_exclude_item_artwork() {
        let kind =
            |ext: &str, edge| IconKey::for_extension(OsStr::new(ext), IconSize::physical(edge));
        let frame = |ext, edge| FrameKey::association(&kind(ext, edge)).unwrap();
        let doc = frame("Docx", 16);
        assert_eq!(doc.id, frame("docx", 16).id);
        let pdf = frame("pdf", 16);
        assert_ne!(doc.id, pdf.id);
        assert!(doc.frames == pdf.frames);
        assert!(doc.frames != frame("docx", 24).frames);
        assert!(FrameKey::association(&kind("", 16)).is_none());
        assert!(FrameKey::association(&kind("jpg", 96)).is_none());
        for file in ["test.lnk", "calc.exe", "icon.ico"] {
            let key = IconKey::for_path(Path::new(file), false, None, 16., 1.);
            assert!(FrameKey::association(&key).is_none());
        }
        let mut preview = kind("jpg", 32);
        preview.thumb = Some("picture.jpg".into());
        assert!(FrameKey::association(&preview).is_none());
        assert!(FrameKey::association(&preview.fallback().unwrap()).is_some());
    }

    #[test]
    fn a_single_snapshot_provides_distinct_pixels_and_misses_are_harmless() {
        let frames = Frames { name: 0, edge: 16 };
        let key = |id| FrameKey { frames, id };
        let mut bytes = Vec::new();
        for id in [1_u64, 2] {
            bytes.extend_from_slice(&id.to_le_bytes());
            bytes.extend(std::iter::repeat_n(id as u8, 16 * 16 * 4));
        }
        let mut reader = Reader(Some((frames, bytes)));
        assert_eq!(reader.get(key(2)).unwrap().get_pixel(3, 5).0, [2; 4]);
        assert_eq!(reader.get(key(1)).unwrap().get_pixel(3, 5).0, [1; 4]);
        assert!(reader.get(key(3)).is_none());
        assert!(
            reader
                .get(FrameKey {
                    frames: Frames { name: 1, edge: 16 },
                    id: 1
                })
                .is_none()
        );
    }
}
