//! Real thumbnail heights in device pixels, not a second cache of images.
//! Only a complete row of landscape pictures can change an icon baseline.
//! Keep the hints with the listing and invalidate them when a new file or
//! a new icon size could occupy the same index.
use super::{Handle, Metrics};
use std::collections::BTreeMap;
use std::ops::Range;

const KEEP: usize = 4096;

#[derive(Default)]
pub(super) struct Heights {
    short: BTreeMap<usize, u16>,
    pub(super) dirty: bool,
}

impl Heights {
    pub(super) fn empty(&self) -> bool {
        self.short.is_empty()
    }

    pub(super) fn trim(&self, mut indices: Range<usize>, edge: f32, scale: f32) -> f32 {
        // A missing thumbnail, an ordinary document or a portrait claims
        // the full image slot. Never move its neighbors up prematurely.
        let tallest = indices.try_fold(0u16, |high, i| Some(high.max(*self.short.get(&i)?)));
        tallest.map_or(0., |h| {
            ((edge * scale).round() - f32::from(h)).max(0.) / scale
        })
    }

    pub(super) fn observe(
        &mut self,
        metrics: Metrics,
        samples: impl Iterator<Item = (usize, u16)>,
    ) -> bool {
        let Some(edge) = metrics.mode.icon_size(metrics.scale) else {
            return false;
        };
        let square = (edge * metrics.scale).round() as u16;
        let mut changed = false;
        let mut last = None;
        for (i, h) in samples {
            if i >= metrics.count || h == 0 {
                continue;
            }
            if h >= square {
                if !self.empty() {
                    changed |= self.short.remove(&i).is_some();
                }
            } else if self.short.get(&i) != Some(&h) {
                self.short.insert(i, h);
                changed = true;
                last = Some(i);
            }
        }
        if self.short.len() > KEEP
            && let Some(center) = last
        {
            self.short.retain(|&i, _| i.abs_diff(center) < KEEP / 2);
        }
        self.dirty |= changed;
        changed
    }
}

impl Handle {
    /// A new folder reserves a square for each image. After a view change
    /// the grid can measure and fit rows to the framed pictures. Pass the
    /// same choice to visible images, queued rows and the lookup cache.
    pub(crate) fn artwork(&self, mode: super::FolderView) -> crate::shell_icons::Artwork {
        use crate::shell_icons::Artwork;
        if !mode.spreads() {
            Artwork::Inline
        } else if self.full_icon_slots {
            Artwork::Grid
        } else {
            Artwork::Fitted
        }
    }

    /// The virtual panel is already being painted. Save the samples for
    /// the next measure so every consumer sees one consistent layout.
    pub(crate) fn thumbnails(
        &self,
        revision: u64,
        samples: impl Iterator<Item = (usize, u16)>,
    ) -> bool {
        if self.full_icon_slots {
            return false;
        }
        let mut current = self.current.borrow_mut();
        let Some(last) = current.as_mut() else {
            return false;
        };
        if !last.metrics.mode.spreads() || last.metrics.revision != revision {
            return false;
        }
        last.pictures.observe(last.metrics, samples)
    }
}
