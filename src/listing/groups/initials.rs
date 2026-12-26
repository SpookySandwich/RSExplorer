//! The groups Windows gives names that begin with Chinese, Japanese or Korean, by the region
//! whose order they are in. The bounds are those of its property system, propsys.dll.
use super::super::NaturalName;
use crate::locale::{Text, tr};
use windows::core::HSTRING;

pub(super) struct Band {
    from: &'static str,
    to: &'static str,
    /// Whether what begins with `to` is still in the group.
    through: bool,
    label: Text,
}

impl Band {
    pub(super) fn label(&self) -> &'static str {
        tr(self.label)
    }
}

const fn band(from: &'static str, to: &'static str, through: bool, label: Text) -> Band {
    Band {
        from,
        to,
        through,
        label,
    }
}

static PINYIN: [Band; 4] = [
    band("\u{5416}", "\u{65EE}", false, Text::PinyinAToF),
    band("\u{65EE}", "\u{5988}", false, Text::PinyinGToL),
    band("\u{5988}", "\u{4ED6}", false, Text::PinyinMToS),
    band("\u{4ED6}", "\u{2A3B2}", true, Text::PinyinTToZ),
];
static STROKES: [Band; 4] = [
    band("\u{4E00}", "\u{341C}", false, Text::Strokes1To8),
    band("\u{341C}", "\u{349D}", false, Text::Strokes9To16),
    band("\u{349D}", "\u{34AA}", false, Text::Strokes17To24),
    band("\u{34AA}", "\u{2A6A5}", true, Text::Strokes25),
];
static JAPANESE: [Band; 2] = [
    band("\u{FF67}", "\u{3093}", true, Text::Kana),
    band("\u{4EDD}", "\u{9ED1}", true, Text::Kanji),
];
static KOREAN: [Band; 5] = [
    band("\u{FFA1}", "\u{FFA7}", false, Text::JamoGiyeokToNieun),
    band("\u{FFA7}", "\u{FFB2}", false, Text::JamoDigeutToMieum),
    band("\u{FFB2}", "\u{FFB7}", false, Text::JamoBieupToSiot),
    band("\u{FFB7}", "\u{FFBA}", false, Text::JamoIeungToJieut),
    band("\u{FFBA}", "\u{FFA0}", true, Text::JamoChieutToHieut),
];

/// None where Windows has only the Latin groups. Another order chosen for a region, such as
/// `zh-CN_stroke`, has a name of its own and no groups here. Nor has Macau: Windows gives it the
/// bounds by sound but sorts its names by strokes, so they mark nothing.
pub(super) fn of(region: &HSTRING) -> &'static [Band] {
    match region.to_string_lossy().as_str() {
        "zh-CN" | "zh-SG" => &PINYIN,
        "zh-TW" | "zh-HK" => &STROKES,
        "ja-JP" => &JAPANESE,
        "ko-KR" => &KOREAN,
        _ => &[],
    }
}

pub(super) fn find(bands: &[Band], name: &str, region: &HSTRING) -> Option<usize> {
    let first = NaturalName::new(name.get(..name.chars().next()?.len_utf8())?);
    let name = NaturalName::new(name);
    bands.iter().position(|band| {
        let to = NaturalName::new(band.to);
        NaturalName::new(band.from).cmp_in(&name, region).is_le()
            && if band.through {
                first.cmp_in(&to, region).is_le()
            } else {
                name.cmp_in(&to, region).is_lt()
            }
    })
}

/// Whether each bound sorts after the one before it.
#[cfg(test)]
pub(super) fn in_order(region: &HSTRING) -> bool {
    let bounds: Vec<_> = of(region)
        .iter()
        .flat_map(|band| [band.from, band.to].map(NaturalName::new))
        .collect();
    bounds.is_sorted_by(|a, b| a.cmp_in(b, region).is_le())
}
