//! GDI draws each caption before it is divided into pieces. Share identical
//! pixel spans between names, preserving kerning, fallback and edge coverage.
//! All new spans in one name share a texture and can be drawn together.
use super::{BLEED, Key};
use gpui::{Bounds, Pixels, Point, RenderImage, Window, point, px, size};
use image::{Frame, RgbaImage};
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hasher},
    rc::Rc,
    sync::Arc,
};

#[derive(Default)]
pub(super) struct Strips(HashMap<u64, Shared>);

struct Page {
    image: Arc<RenderImage>,
}

struct Shared {
    // Only cache entries own the page. Painting takes just the image.
    page: Rc<Page>,
    x: i32,
    width: i32,
    users: usize,
}

struct Part {
    left: i32,
    source: i32,
    width: i32,
    image: Arc<RenderImage>,
    shared: Option<u64>,
}

pub(super) struct Ink {
    pub(super) width: i32,
    pub(super) height: i32,
    parts: Box<[Part]>,
}

impl Ink {
    pub(super) fn single(pixels: RgbaImage) -> Arc<Self> {
        let width = pixels.width() as i32;
        Arc::new(Self {
            width,
            height: pixels.height() as i32,
            parts: Box::new([Part {
                left: 0,
                source: 0,
                width,
                image: Arc::new(RenderImage::new([Frame::new(pixels)])),
                shared: None,
            }]),
        })
    }

    pub(super) fn paint(
        &self,
        origin: Point<Pixels>,
        clip: Bounds<Pixels>,
        window: &mut Window,
    ) -> bool {
        let scale = window.scale_factor();
        let off = |x: i32| px(x as f32 / scale);
        let mut pieces = self.parts.iter().peekable();
        while let Some(part) = pieces.next() {
            let mut width = part.width;
            while let Some(next) = pieces.peek() {
                if !Arc::ptr_eq(&part.image, &next.image)
                    || next.left != part.left + width
                    || next.source != part.source + width
                {
                    break;
                }
                width += next.width;
                pieces.next();
            }
            let frame = Bounds::new(
                origin + point(off(part.left - part.source), px(0.)),
                size(off(part.image.size(0).width.0), off(self.height)),
            );
            let rect = Bounds::new(
                origin + point(off(part.left), px(0.)),
                size(off(width), off(self.height)),
            );
            if window
                .paint_image(
                    clip.intersect(&rect),
                    frame,
                    Default::default(),
                    part.image.clone(),
                    0,
                    false,
                )
                .is_err()
            {
                return false;
            }
        }
        true
    }
}

fn columns(bytes: &[u8], stride: i32, x: i32, width: i32) -> impl Iterator<Item = &[u8]> {
    let start = x as usize * 4;
    let end = start + width as usize * 4;
    bytes
        .chunks_exact(stride as usize * 4)
        .map(move |row| &row[start..end])
}

impl Strips {
    pub(super) fn store(&mut self, key: &Key, pixels: RgbaImage, advances: &[i32]) -> Arc<Ink> {
        let width = pixels.width() as i32;
        let height = pixels.height() as i32;
        if key.nominal || width < height * 3 || width > 1024 {
            return Ink::single(pixels);
        }
        let mut spans = Vec::with_capacity(advances.len() + 1);
        let mut first = 0;
        let mut pending = HashMap::<u64, (i32, i32, i32)>::new();
        let mut packed_width = 0;
        for end in advances.iter().map(|x| x + BLEED).chain([width]) {
            if end <= first || end > width {
                continue;
            }
            let left = first;
            first = end;
            let len = end - left;
            let rows = || columns(pixels.as_raw(), width, left, len);
            let mut hash = DefaultHasher::new();
            hash.write_i32(len);
            let mut visible = false;
            for row in rows() {
                visible |= row.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
                hash.write(row);
            }
            if !visible {
                continue;
            }
            let id = hash.finish();
            if let Some(stored) = self.0.get(&id) {
                let image = &stored.page.image;
                if stored.width != len
                    || !columns(
                        image.as_bytes(0).unwrap(),
                        image.size(0).width.0,
                        stored.x,
                        len,
                    )
                    .eq(rows())
                {
                    return Ink::single(pixels);
                }
            } else if let Some(&(x, w, _)) = pending.get(&id) {
                if w != len || !columns(pixels.as_raw(), width, x, w).eq(rows()) {
                    return Ink::single(pixels);
                }
            } else {
                pending.insert(id, (left, len, packed_width));
                packed_width += len;
            }
            spans.push((id, left, len));
        }
        if packed_width > 0 {
            let mut packed = RgbaImage::new(packed_width as u32, height as u32);
            for &(from, len, to) in pending.values() {
                let start = to as usize * 4;
                let end = start + len as usize * 4;
                let target = packed.as_mut().chunks_exact_mut(packed_width as usize * 4);
                for (row, src) in target.zip(columns(pixels.as_raw(), width, from, len)) {
                    row[start..end].copy_from_slice(src);
                }
            }
            let page = Rc::new(Page {
                image: Arc::new(RenderImage::new([Frame::new(packed)])),
            });
            for (id, (_, len, x)) in pending {
                self.0.insert(
                    id,
                    Shared {
                        page: page.clone(),
                        x,
                        width: len,
                        users: 0,
                    },
                );
            }
        }
        let mut parts = Vec::with_capacity(spans.len());
        for (id, left, len) in spans {
            let stored = self.0.get_mut(&id).unwrap();
            stored.users += 1;
            parts.push(Part {
                left,
                source: stored.x,
                width: len,
                image: stored.page.image.clone(),
                shared: Some(id),
            });
        }
        Arc::new(Ink {
            width,
            height,
            parts: parts.into_boxed_slice(),
        })
    }

    pub(super) fn release(&mut self, ink: &Ink, dropped: &mut Vec<Arc<RenderImage>>) {
        for part in &ink.parts {
            if let Some(key) = part.shared {
                let Some(entry) = self.0.get_mut(&key) else {
                    continue;
                };
                entry.users -= 1;
                if entry.users > 0 {
                    continue;
                }
                let last = Rc::strong_count(&entry.page) == 1;
                self.0.remove(&key);
                if !last {
                    continue;
                }
            }
            dropped.push(part.image.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::raster;
    use super::*;

    fn make(text: &str, height: i32) -> Key {
        Key {
            text: text.to_owned().into(),
            nominal: false,
            height,
            ink: 0xffffff,
            paper: 0x191919,
        }
    }

    #[test]
    fn shared_pieces_reproduce_gdi_coverage_exactly() {
        let mut cache = Strips::default();
        let mut stored = Vec::new();
        for name in [
            "2026-09-15 photograph (2).jpg",
            "日本語 123 𠮷野家 ５.png",
            "A\u{301}bc 33 مرحبا 👨‍👩‍👦 42",
            "There and back again.txt",
            "0000 1111 2222",
        ] {
            for height in [12, 15, 18, 21, 24] {
                let key = make(name, height);
                for width in [91, 182, 640] {
                    let (pixels, _, _, advances) = raster(&key, width).unwrap();
                    let ink = cache.store(&key, pixels.clone(), &advances);
                    let mut rebuilt = RgbaImage::new(pixels.width(), pixels.height());
                    for part in &ink.parts {
                        let wide = part.image.size(0).width.0 as u32;
                        let data = part.image.as_bytes(0).unwrap();
                        for (y, row) in
                            columns(data, wide as i32, part.source, part.width).enumerate()
                        {
                            for (x, p) in row.as_chunks::<4>().0.iter().enumerate() {
                                rebuilt.put_pixel(
                                    part.left as u32 + x as u32,
                                    y as u32,
                                    image::Rgba(*p),
                                );
                            }
                        }
                    }
                    assert!(
                        pixels
                            .pixels()
                            .zip(rebuilt.pixels())
                            .all(|(a, b)| a == b || (a[3] == 0 && b[3] == 0)),
                        "height {height}, width {width}, {name}"
                    );
                    stored.push(ink);
                }
            }
        }
        for ink in stored {
            cache.release(&ink, &mut Vec::new());
        }
        assert!(cache.0.is_empty());
    }

    #[test]
    fn a_piece_is_released_only_after_the_last_label_leaves_the_cache() {
        let mut cache = Strips::default();
        let mut label = |text| {
            let key = make(text, 12);
            let (pixels, _, _, advances) = raster(&key, 300).unwrap();
            cache.store(&key, pixels, &advances)
        };
        let a = label("Trip 3312 - picture.jpg");
        let b = label("Trip 3491 - picture.jpg");
        let shared = a
            .parts
            .iter()
            .find(|part| {
                b.parts
                    .iter()
                    .any(|other| Arc::ptr_eq(&part.image, &other.image))
            })
            .unwrap();
        let mut dropped = Vec::new();
        cache.release(&a, &mut dropped);
        assert!(!dropped.contains(&shared.image));
        cache.release(&b, &mut dropped);
        assert_eq!(
            dropped
                .iter()
                .filter(|r| Arc::ptr_eq(r, &shared.image))
                .count(),
            1
        );
        assert!(cache.0.is_empty());
    }
}
