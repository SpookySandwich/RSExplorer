//! Segoe UI caption metrics. Keep ranges into the original UTF-8 name so
//! painting, search highlights and truncation use exactly the measured rows.
use crate::list_text::Measurer;
pub(crate) use crate::list_text::line_height;
use std::ops::Range;

/// Native captions have an extra logical pixel at the trailing edge.
/// For multiple lines Windows snaps the block to a pixel first, then
/// centers each run inside it. Return a content width and leading inset.
/// The inset moves the center by half its width, even for one device pixel.
/// GPUI snaps authored offsets to whole pixels before laying out a flex row.
pub(crate) fn centered_box(wrap: Option<Wrap>, mode: super::FolderView, scale: f32) -> (f32, f32) {
    let unit = scale.round();
    let Some(wrap) = wrap.filter(|w| w.width_px > 0) else {
        return (mode.label_width(scale), unit / scale);
    };
    let width = wrap.width_px as f32;
    let center = ((mode.item_width(scale) * scale).round() - width) * 0.5;
    (
        width / scale,
        2. * ((center + unit * 0.5).floor() - center) / scale,
    )
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Wrap {
    ends: [u32; 4],
    width_px: i32,
    pub(crate) sync_slot: bool,
}

impl Wrap {
    pub(crate) fn new(name: &str, width: f32, measure: &mut Measurer) -> Self {
        let mut wrap = Self::with_limit(name, width, measure, 4);
        if wrap.lines() > 1 {
            wrap.width_px = measure.wrapped_width_px(name, width);
        }
        wrap
    }

    /// The provider glyph sits in its own column beside the entire
    /// caption. Text wraps in the remaining width, including the last line.
    pub(crate) fn synced(name: &str, width: f32, measure: &mut Measurer) -> Self {
        let available = (width - crate::item_view::columns::STATUS_ICON).max(1.);
        let mut wrap = Self::with_limit(name, available, measure, 4);
        wrap.width_px = measure.wrapped_width_px(name, available);
        wrap.sync_slot = true;
        wrap
    }

    pub(crate) fn tile(name: &str, width: f32, measure: &mut Measurer) -> Self {
        Self::with_limit(name, width, measure, 2)
    }

    fn with_limit(name: &str, width: f32, measure: &mut Measurer, limit: usize) -> Self {
        let mut result = Self::default();
        let mut start = 0;
        for (index, end) in result.ends.iter_mut().take(limit).enumerate() {
            let tail = &name[start..];
            if tail.is_empty() {
                break;
            }
            let split = measure.line_end(tail, width);
            if split >= tail.len() || index + 1 == limit {
                *end = name.len() as u32;
                break;
            }
            *end = (start + split) as u32;
            start = crate::list_text::next_line(name, start + split);
        }
        result
    }

    pub(crate) fn lines(self) -> usize {
        self.ends.iter().take_while(|&&end| end != 0).count().max(1)
    }

    pub(crate) fn ranges(self, name: &str) -> impl Iterator<Item = Range<usize>> + '_ {
        let mut start = 0;
        self.ends
            .into_iter()
            .take_while(|end| *end != 0)
            .filter_map(move |end| {
                let end = end as usize;
                name.get(end..)?;
                let range = start..end;
                start = crate::list_text::next_line(name, end);
                name.get(range.clone()).is_some().then_some(range)
            })
    }

    pub(crate) fn clipped(self, name: &str, width: f32, scale: f32) -> bool {
        let width = if self.width_px > 0 {
            self.width_px as f32 / scale
        } else {
            width
        };
        self.lines() >= 2
            && self
                .ranges(name)
                .last()
                .is_some_and(|tail| crate::list_text::measure(&name[tail], scale) > width)
    }
}
