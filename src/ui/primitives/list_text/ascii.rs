//! GDI's single-line DrawText advances for printable ASCII. A listing
//! measures many names in the same face. One placement per *leading*
//! character covers every following character, even in another folder.
//! Other scripts stay with the native string shaper and font fallback.

use std::sync::OnceLock;
use windows::Win32::Graphics::Gdi::{GCP_RESULTSW, GCP_USEKERNING, GetCharacterPlacementW, HDC};

const START: u8 = b' ';
const PRINTABLE: usize = (b'~' - START + 1) as usize;
const END: usize = PRINTABLE;
type Row = [u8; PRINTABLE + 1];

struct Metrics {
    pairs: [OnceLock<Option<Row>>; PRINTABLE],
}

fn metrics(height: i32) -> Option<&'static Metrics> {
    // Surface always selects regular Segoe UI. Index by device pixel height,
    // so two open windows at different DPIs can share the cache without churn.
    static SIZES: [OnceLock<Box<Metrics>>; 97] = [const { OnceLock::new() }; 97];
    Some(SIZES.get(height as usize)?.get_or_init(|| {
        Box::new(Metrics {
            pairs: [const { OnceLock::new() }; PRINTABLE],
        })
    }))
}

fn row(dc: HDC, first: u8) -> Option<Row> {
    // The advance of the first character of each pair includes the kerning
    // adjustment. A final unpaired character supplies its standalone width.
    const LEN: usize = PRINTABLE * 2 + 1;
    let mut sample = [u16::from(first); LEN];
    for (i, ch) in sample.iter_mut().skip(1).step_by(2).enumerate() {
        *ch = u16::from(START) + i as u16;
    }
    let mut advances = [0; LEN];
    let mut results = GCP_RESULTSW {
        lStructSize: size_of::<GCP_RESULTSW>() as u32,
        nGlyphs: LEN as u32,
        lpDx: advances.as_mut_ptr(),
        ..Default::default()
    };
    if unsafe { GetCharacterPlacementW(dc, &sample, i32::MAX, &mut results, GCP_USEKERNING) } == 0
        || results.nGlyphs as usize != LEN
    {
        return None;
    }
    let mut widths = [0; PRINTABLE + 1];
    for (width, &value) in widths.iter_mut().zip(advances.iter().step_by(2)) {
        *width = u8::try_from(value).ok().filter(|v| *v != 0)?;
    }
    Some(widths)
}

/// Report the natural width of every prefix, excluding any adjustment
/// that would depend on a letter *after* the cut.
pub(super) fn measure(
    dc: HDC,
    height: i32,
    text: &str,
    prefix: impl FnMut(usize, i32),
) -> Option<i32> {
    advances(dc, height, text, true, prefix)
}

/// Width of the individual glyphs before pair kerning. DirectUI uses
/// these advances to allocate a property slot, then draws its text kerned.
pub(super) fn nominal(dc: HDC, height: i32, text: &str) -> Option<i32> {
    advances(dc, height, text, false, |_, _| {})
}

pub(super) fn advances(
    dc: HDC,
    height: i32,
    text: &str,
    kern: bool,
    mut prefix: impl FnMut(usize, i32),
) -> Option<i32> {
    let bytes = text.as_bytes();
    if !bytes.iter().all(|b| (START..=b'~').contains(b)) {
        return None;
    }
    let metrics = metrics(height)?;
    let mut width = 0;
    for (index, &first) in bytes.iter().enumerate() {
        let slot = &metrics.pairs[usize::from(first - START)];
        let widths = slot.get_or_init(|| row(dc, first)).as_ref()?;
        let next = if kern {
            bytes
                .get(index + 1)
                .map_or(END, |b| usize::from(*b - START))
        } else {
            END
        };
        prefix(index, width + i32::from(widths[END]));
        width += i32::from(widths[next]);
    }
    Some(width)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_agrees_with_native_single_line_labels() {
        for height in [12, 15, 18, 21, 24, 30] {
            let surface = super::super::Surface::new(height).unwrap();
            for text in [
                "Type",
                "Text Document",
                "Data & records",
                "AVatar",
                "Report.docx",
                "To work",
                "Microsoft Word Doc...",
                "You",
                "Quarterly report 1999.txt",
                "  ",
            ] {
                let wide = text.encode_utf16().collect::<Vec<_>>();
                let mut size = windows::Win32::Foundation::SIZE::default();
                unsafe {
                    windows::Win32::Graphics::Gdi::GetTextExtentPoint32W(
                        surface.0, &wide, &mut size,
                    )
                }
                .unwrap();
                assert_eq!(nominal(surface.0, height, text), Some(size.cx));
                let mut prefixes = vec![];
                let got = measure(surface.0, height, text, |_, width| prefixes.push(width));
                for (i, width) in prefixes.into_iter().enumerate() {
                    let mut utf16 = text[..=i].encode_utf16().collect::<Vec<_>>();
                    let actual = super::super::extent(surface.0, &mut utf16).unwrap();
                    assert_eq!(actual.cx, width, "{text} at {height}px, prefix {i}");
                    if i + 1 == text.len() {
                        assert_eq!(got, Some(width));
                    }
                }
            }
            assert!(measure(surface.0, height, "汉字🌈", |_, _| unreachable!()).is_none());
        }
    }
}
