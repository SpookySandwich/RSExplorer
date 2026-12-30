//! Use the same word stops for the mouse and keyboard in a Windows
//! filename edit. A stop can follow whitespace, divide punctuation or
//! mark a change of script. It need not be a Unicode word boundary.
use std::{ops::Range, ptr};
use unicode_segmentation::UnicodeSegmentation;
use windows::Win32::{
    Globalization::{SSA_BREAK, ScriptString_pLogAttr, ScriptStringAnalyse, ScriptStringFree},
    Graphics::Gdi::HDC,
};

/// UTF-8 byte offsets, including both endpoints. Query only on word
/// gestures, so typing, selection drags and idle carets do no extra work.
fn stops(text: &str) -> Vec<usize> {
    let mut boundaries = vec![0];
    if text.is_empty() {
        return boundaries;
    }
    if !native_stops(text, &mut boundaries) {
        boundaries.extend(
            text.unicode_word_indices()
                .map(|(i, _)| i)
                .filter(|i| *i != 0),
        );
    }
    boundaries.push(text.len());
    boundaries
}

fn native_stops(text: &str, result: &mut Vec<usize>) -> bool {
    // Keep oversized clipboard input out of the native analysis buffer.
    if text.len() > 32_768 {
        return false;
    }
    let wide: Vec<_> = text.encode_utf16().collect();
    let count = wide.len() as i32;
    let mut analysis = ptr::null_mut();
    // SSA_BREAK needs no device context or font. Uniscribe owns one
    // SCRIPT_LOGATTR for every UTF-16 unit until ScriptStringFree.
    unsafe {
        if ScriptStringAnalyse(
            HDC::default(),
            wide.as_ptr().cast(),
            count,
            count * 3 / 2 + 16,
            -1,
            SSA_BREAK,
            0,
            None,
            None,
            None,
            None,
            ptr::null(),
            &mut analysis,
        )
        .is_err()
            || analysis.is_null()
        {
            return false;
        }
        let flags = ScriptString_pLogAttr(analysis);
        if !flags.is_null() {
            const WORD_STOP: u8 = 1 << 3;
            let mut unit = 0;
            for (index, cluster) in text.grapheme_indices(true) {
                if index > 0 && (*flags.add(unit))._bitfield & WORD_STOP != 0 {
                    result.push(index);
                }
                unit += cluster.encode_utf16().count();
            }
        }
        let _ = ScriptStringFree(&mut analysis);
        !flags.is_null()
    }
}

/// Ctrl+Left and double-click take the word just before the nearest
/// character insertion position, including its trailing spaces.
pub(super) fn at(text: &str, caret: usize) -> Range<usize> {
    let edges = stops(text);
    let i = edges.partition_point(|&p| p < caret).saturating_sub(1);
    edges[i]..edges.get(i + 1).copied().unwrap_or(text.len())
}

pub(super) fn next(text: &str, caret: usize) -> usize {
    stops(text)
        .into_iter()
        .find(|&p| p > caret)
        .unwrap_or(text.len())
}

/// What the text of the address bar and the search box is divided by. They are controls of
/// another kind than the one for a file name, with stops of their own.
#[derive(Clone, Copy, PartialEq)]
enum Run {
    Space,
    Word,
    Hiragana,
    Katakana,
    /// A word by itself.
    Ideograph,
    Punctuation,
}

impl Run {
    fn of(c: char) -> Self {
        match c {
            _ if c.is_whitespace() => Self::Space,
            '\u{3041}'..='\u{309F}' => Self::Hiragana,
            '\u{30A0}'..='\u{30FF}' => Self::Katakana,
            '\u{3005}'..='\u{3007}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{AC00}'..='\u{D7A3}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{20000}'..='\u{3FFFF}' => Self::Ideograph,
            _ if c.is_alphanumeric() => Self::Word,
            _ => Self::Punctuation,
        }
    }
}

/// Where Ctrl and an arrow stop in the address bar and the search box: where another run
/// begins. Spaces belong to what is before them, and an apostrophe to the word it is in.
pub(super) fn field_stops(text: &str) -> impl Iterator<Item = usize> {
    let mut before = None;
    text.grapheme_indices(true)
        .filter_map(move |(at, cluster)| {
            let mut run = Run::of(cluster.chars().next()?);
            if cluster == "'"
                && before == Some(Run::Word)
                && text[at + 1..]
                    .chars()
                    .next()
                    .is_some_and(|next| Run::of(next) == Run::Word)
            {
                run = Run::Word;
            }
            let stop = run != Run::Space && (before != Some(run) || run == Run::Ideograph);
            before = Some(run);
            stop.then_some(at)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The numbers are File Explorer's own, counted in letters.
    #[test]
    fn fields_have_the_word_stops_of_file_explorer() {
        for (text, expected) in [
            (
                r"C:\one  two\\three-four a.b_c(1) 20%..x",
                &[
                    0, 1, 3, 8, 11, 13, 18, 19, 24, 25, 26, 27, 28, 29, 30, 31, 33, 35, 38,
                ][..],
            ),
            ("it's 报告文件a1 été, end ", &[0, 5, 6, 7, 8, 9, 12, 15, 17]),
            ("かなカナ한글 字abc，。x", &[0, 2, 4, 5, 7, 8, 11, 13]),
            (
                "a'b 'c' +6=7 x@y.z&&",
                &[0, 4, 5, 6, 8, 9, 10, 11, 13, 14, 15, 16, 17, 18],
            ),
        ] {
            let stops: Vec<_> = field_stops(text)
                .map(|at| text[..at].chars().count())
                .collect();
            assert_eq!(stops, expected, "{text}");
        }
    }

    #[test]
    fn filename_words_follow_windows_edit_selection() {
        assert_eq!(at("", 0), 0..0);
        assert_eq!(at("notes.txt", 0), 0..9);
        assert_eq!(at("notes.txt", 5), 0..9);
        assert_eq!(next("notes.txt", 0), 9);
        assert_eq!(at("Beta folder", 5), 0..5);
        assert_eq!(at("Beta folder", 6), 5..11);
        assert_eq!(next("Beta folder", 5), 11);
        assert_eq!(
            stops("02.A-B_C!.(v1)  another   test"),
            [0, 5, 10, 16, 26, 30]
        );
        assert_eq!(stops("06.letters&.more[34]"), [0, 16, 20]);
        assert_eq!(at("07 more spaces   yes", 14), 8..17);
    }

    #[test]
    fn byte_boundaries_remain_whole_graphemes() {
        for text in [
            "βητα  5",
            "e\u{301} 名.2",
            "hello😎world 过去你好-test.2.txt",
            "👨‍👩‍👧‍👧.txt",
        ] {
            for boundary in stops(text) {
                assert!(text.is_char_boundary(boundary));
                assert!(
                    boundary == text.len()
                        || text.grapheme_indices(true).any(|(at, _)| at == boundary)
                );
            }
        }
    }
}
