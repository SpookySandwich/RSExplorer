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
