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

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_segmentation::UnicodeSegmentation;
    #[test]
    fn wraps_whole_words_then_elides_the_fourth_line() {
        let mut gdi = Measurer::new(2.).unwrap();
        let name = "0000 Folder item with a long name (Notes for design review)";
        let medium = crate::folder_views::FolderView::Medium.label_width(2.);
        let wrap = Wrap::new(name, medium, &mut gdi);
        let parts = wrap.ranges(name).map(|r| &name[r]).collect::<Vec<_>>();
        assert_eq!(
            parts,
            [
                "0000",
                "Folder item",
                "with a long",
                "name (Notes for design review)"
            ]
        );
        assert!(wrap.clipped(name, medium, 2.));
        assert_eq!(Wrap::new("Alpha folder", medium, &mut gdi).lines(), 2);
        assert_eq!(Wrap::new("Beta folder", medium, &mut gdi).lines(), 1);
        let width = crate::folder_views::FolderView::Large.label_width(2.);
        assert_eq!(Wrap::new("02 Clandestine.txt", width, &mut gdi).lines(), 2);
    }
    #[test]
    fn sync_icons_leave_space_alongside_all_caption_lines() {
        use crate::folder_views::FolderView::{Large, Medium};
        let mut measure = Measurer::new(1.).unwrap();
        let name = "01-Left & test.txt";
        let large = Large.label_width(1.);
        let plain = Wrap::new(name, large, &mut measure);
        assert_eq!(plain.lines(), 1);
        let synced = Wrap::synced(name, large, &mut measure);
        assert_eq!(
            synced.ranges(name).map(|r| &name[r]).collect::<Vec<_>>(),
            ["01-Left &", "test.txt"]
        );
        let small = Wrap::synced(name, Medium.label_width(1.), &mut measure);
        assert_eq!(
            small.ranges(name).map(|r| &name[r]).collect::<Vec<_>>(),
            ["01-Left", "& test.txt"]
        );
        assert!(synced.sync_slot && !plain.sync_slot);
    }
    #[test]
    fn multiline_titles_center_the_block_before_the_line() {
        use crate::folder_views::FolderView::Medium;
        for (name, scale, expected) in [
            ("Beta folder", 1., [1., 0.]),
            ("Photos", 1., [1., 0.]),
            ("Alpha folder", 1., [0., 0.]),
            ("Gamma folder", 1., [0., 1.]),
            ("Alpha folder", 2., [0.5, 0.5]),
            ("Gamma folder", 2., [0., 0.5]),
            ("Report.docx", 2., [0.5, 0.5]),
            ("photo1.png", 2., [0.5, 0.5]),
            ("Report.docx", 1., [0., 0.]),
        ] {
            let width = Medium.label_width(scale);
            let mut measure = Measurer::new(scale).unwrap();
            let wrap = Wrap::new(name, width, &mut measure);
            let (_, inset) = centered_box(Some(wrap), Medium, scale);
            let cell = (Medium.item_width(scale) * scale).round();
            let mut offsets = [0.; 2];
            for (result, range) in offsets.iter_mut().zip(wrap.ranges(name)) {
                let origin = (cell - measure.width(&name[range]) * scale) * 0.5;
                *result = ((origin + inset * scale * 0.5).floor() - origin.floor()) / scale;
            }
            assert_eq!(&offsets[..2], &expected);
        }
    }
    #[test]
    fn tile_wrap_uses_windows_breaks_around_full_width_text() {
        let mut gdi = Measurer::new(1.).unwrap();
        for (name, width, expected) in [
            (
                "03 hello😎world 过去你好-test.2.txt",
                183.,
                "03 hello😎world 过去你好",
            ),
            ("13 文字-hello-more-letters-to-read-here", 187., "13 文字"),
            (
                "19 Long Chinese中文文字abcdef.xml",
                187.,
                "19 Long Chinese中文文字",
            ),
        ] {
            let wrap = Wrap::tile(name, width, &mut gdi);
            let first = wrap.ranges(name).next().unwrap();
            assert_eq!(&name[first], expected);
        }
    }

    #[test]
    fn every_wrap_is_a_valid_grapheme_boundary() {
        let mut gdi = Measurer::new(1.25).unwrap();
        let text = "a \u{301}🧑‍💻名📁a\u{301}🧑‍💻名📁";
        for width in [1., 12., 28., 40., 64.] {
            let ends: Vec<_> = text
                .grapheme_indices(true)
                .map(|(i, _)| i)
                .chain([text.len()])
                .collect();
            let wrap = Wrap::new(text, width, &mut gdi);
            for r in wrap.ranges(text) {
                assert!(ends.contains(&r.start) && ends.contains(&r.end));
            }
        }
    }
}
