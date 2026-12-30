//! Words as File Explorer compares them. It splits a name with the word breaker Windows has for
//! the display language and looks for each word of the search at the start of one of them, so
//! `88` is not found in `$88`. The comparison ignores case, accents and character width.
use rsexplorer_index::Test;
use std::{cell::RefCell, rc::Rc};
use windows::{
    Win32::{
        Foundation::LPARAM,
        Globalization::{
            COMPARE_STRING_FLAGS, CSTR_EQUAL, CompareStringEx, FIND_ENDSWITH, FIND_FROMSTART,
            FIND_STARTSWITH, FindNLSStringEx, GetUserDefaultUILanguage, NORM_IGNORECASE,
            NORM_IGNOREKANATYPE, NORM_IGNORENONSPACE, NORM_IGNOREWIDTH,
        },
        Storage::IndexServer::{IPhraseSink, WORDREP_BREAK_TYPE},
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            Search::{IWordBreaker, IWordSink, IWordSink_Impl, TEXT_SOURCE},
        },
    },
    core::{BOOL, GUID, HRESULT, PCWSTR, implement},
};

type Ranges = Rc<RefCell<Vec<(usize, usize)>>>;

/// Where a word is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub(super) start: usize,
    pub(super) end: usize,
    /// Only the beginning of a word, before a character that is one by itself.
    cut: bool,
}

/// Splits text into words. One belongs to the thread that made it.
pub(super) struct Breaker {
    breaker: IWordBreaker,
    sink: IWordSink,
    found: Ranges,
}

#[implement(IWordSink)]
struct Sink(Ranges);

#[allow(non_snake_case)]
impl IWordSink_Impl for Sink_Impl {
    fn PutWord(&self, _: u32, _: &PCWSTR, length: u32, start: u32) -> windows::core::Result<()> {
        self.0
            .borrow_mut()
            .push((start as usize, (start + length) as usize));
        Ok(())
    }
    /// Another form of a word, such as 1000 for 1,000.
    fn PutAltWord(&self, _: u32, _: &PCWSTR, _: u32, _: u32) -> windows::core::Result<()> {
        Ok(())
    }
    fn StartAltPhrase(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn EndAltPhrase(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn PutBreak(&self, _: WORDREP_BREAK_TYPE) -> windows::core::Result<()> {
        Ok(())
    }
}

/// The breaker is given the whole text at once.
unsafe extern "system" fn no_more(_: *mut TEXT_SOURCE) -> HRESULT {
    // WBREAK_E_END_OF_TEXT, which is not in the metadata.
    HRESULT(0x8004_1780_u32 as i32)
}

impl Breaker {
    /// The breaker for the display language, as the query parser is given it.
    pub(super) fn new() -> Option<Self> {
        use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};
        let languages = RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey(r"SYSTEM\CurrentControlSet\Control\ContentIndex\Language")
            .ok()?;
        let wanted = u32::from(unsafe { GetUserDefaultUILanguage() });
        let mut neutral = None;
        for name in languages.enum_keys().flatten() {
            let Ok(key) = languages.open_subkey(&name) else {
                continue;
            };
            let class = key
                .get_value::<String, _>("WBreakerClass")
                .ok()
                .and_then(|class| GUID::try_from(class.trim_matches(['{', '}'])).ok());
            let locale = key.get_value::<u32, _>("Locale").unwrap_or_default();
            if locale == wanted {
                if let Some(breaker) = class.and_then(|class| Self::with_class(&class)) {
                    return Some(breaker);
                }
            } else if locale == 0 {
                neutral = class;
            }
        }
        Self::with_class(&neutral?)
    }

    fn with_class(class: &GUID) -> Option<Self> {
        let breaker: IWordBreaker =
            unsafe { CoCreateInstance(class, None, CLSCTX_INPROC_SERVER) }.ok()?;
        let mut license = BOOL(0);
        unsafe { breaker.Init(false, 256, &mut license) }.ok()?;
        let found = Ranges::default();
        Some(Self {
            breaker,
            sink: Sink(found.clone()).into(),
            found,
        })
    }

    /// Where each word of a name is.
    pub(super) fn words(&self, text: &[u16]) -> Vec<Place> {
        const UNDERSCORE: u16 = b'_' as u16;
        let mut words = self.split(text);
        if text.contains(&UNDERSCORE) {
            // An underscore can be part of a word, or stand for a space.
            let spaced: Vec<u16> = text
                .iter()
                .map(|&unit| if unit == UNDERSCORE { 0x20 } else { unit })
                .collect();
            words.extend(self.split(&spaced));
        }
        // The breaker of another language runs over the characters that are words by themselves.
        let mut places: Vec<_> = words
            .into_iter()
            .filter_map(|(start, end)| {
                let length = text[start..end]
                    .iter()
                    .position(|&unit| alone(unit) || katakana(unit));
                Some(Place {
                    start,
                    end: length.map_or(end, |length| start + length),
                    cut: length.is_some(),
                })
                .filter(|place| place.start < place.end)
            })
            .collect();
        places.extend(characters(text).map(|(start, end)| Place {
            start,
            end,
            cut: false,
        }));
        places
    }

    fn split(&self, text: &[u16]) -> Vec<(usize, usize)> {
        self.found.borrow_mut().clear();
        let mut source = TEXT_SOURCE {
            pfnFillTextBuffer: Some(no_more),
            awcBuffer: PCWSTR(text.as_ptr()),
            iEnd: text.len() as u32,
            iCur: 0,
        };
        let _ = unsafe {
            self.breaker
                .BreakText(&mut source, &self.sink, None::<&IPhraseSink>)
        };
        let mut words = std::mem::take(&mut *self.found.borrow_mut());
        words.retain(|&(start, end)| start < end && end <= text.len());
        words
    }
}

/// Chinese characters, hiragana and Hangul syllables are words by themselves, and a run of
/// katakana is one, whatever the language.
fn characters(text: &[u16]) -> impl Iterator<Item = (usize, usize)> + '_ {
    text.iter().enumerate().filter_map(move |(i, &unit)| {
        if alone(unit) {
            return Some((i, i + 1));
        }
        if !katakana(unit) || i > 0 && katakana(text[i - 1]) {
            return None;
        }
        let length = text[i..].iter().take_while(|&&u| katakana(u)).count();
        Some((i, i + length))
    })
}

fn katakana(unit: u16) -> bool {
    matches!(unit, 0x30A0..=0x30FF | 0xFF66..=0xFF9F)
}

fn alone(unit: u16) -> bool {
    matches!(unit, 0x3040..=0x309F | 0x3400..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF)
}

/// What a search asks for by one condition: words that must all be there, in any order.
#[derive(Clone, Debug, Default)]
pub(super) struct Term {
    words: Vec<Vec<u16>>,
    /// Explorer finds nothing for words with a slash between them, which no name can have.
    impossible: bool,
}

impl Term {
    pub(super) fn new(text: &str, breaker: &Breaker) -> Self {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut words = Vec::new();
        for (start, end) in breaker.split(&units) {
            // The characters that are words by themselves are asked for one by one.
            let runs = units[start..end]
                .chunk_by(|&a, &b| !alone(a) && !alone(b) && katakana(a) == katakana(b));
            words.extend(
                runs.map(|run| plain(run).to_vec())
                    .filter(|w| !w.is_empty()),
            );
        }
        if text.trim_matches('/').contains('/') {
            return Self {
                words: Vec::new(),
                impossible: true,
            };
        }
        Self {
            words,
            impossible: false,
        }
    }

    /// What the index is asked for: every name that this may be in.
    pub(super) fn wanted(&self) -> Test {
        if self.impossible {
            return Test::nothing();
        }
        let word = |word: &Vec<u16>| String::from_utf16(word).map_or(Test::anything(), Test::Word);
        Test::all(self.words.iter().map(word).collect())
    }

    pub(super) fn into_words(self) -> impl Iterator<Item = Vec<u16>> {
        self.words.into_iter()
    }

    /// Whether every word is the start of one in `text`, or the whole of one. A term without
    /// words, such as `&`, asks for nothing.
    pub(super) fn is_in(&self, text: &[u16], whole: bool, breaker: &Breaker) -> bool {
        if self.words.is_empty() {
            return !self.impossible;
        }
        if !self.words.iter().all(|word| possible(text, word)) {
            return false;
        }
        let places = breaker.words(text);
        self.words.iter().all(|word| {
            places
                .iter()
                .filter(|place| !(whole && place.cut))
                .any(|place| starts(&text[place.start..place.end], word, whole))
        })
    }
}

/// Explorer looks for $100 as 100 and for C$ as C, though a name keeps the sign.
fn plain(word: &[u16]) -> &[u16] {
    let digit = |unit: u16| (0x30..=0x39).contains(&unit);
    match word {
        [0x24 | 0xA3 | 0xA5 | 0x20AC, rest @ ..] if rest.first().is_some_and(|&u| digit(u)) => rest,
        [rest @ .., 0x24] if rest.last().is_none_or(|&u| !digit(u)) => rest,
        _ => word,
    }
}
/// Most names do not have the letters at all. Say so without splitting them.
fn possible(text: &[u16], word: &[u16]) -> bool {
    let ascii = |text: &[u16]| text.iter().all(|&unit| unit < 128);
    if !ascii(text) || !ascii(word) {
        return true;
    }
    let lower = |unit: u16| (unit as u8).to_ascii_lowercase();
    text.windows(word.len())
        .any(|part| part.iter().zip(word).all(|(&a, &b)| lower(a) == lower(b)))
}

const ALIKE: COMPARE_STRING_FLAGS = COMPARE_STRING_FLAGS(
    NORM_IGNORECASE.0 | NORM_IGNORENONSPACE.0 | NORM_IGNOREWIDTH.0 | NORM_IGNOREKANATYPE.0,
);

fn starts(text: &[u16], word: &[u16], whole: bool) -> bool {
    if whole {
        return unsafe { CompareStringEx(PCWSTR::null(), ALIKE, text, word, None, None, None) }
            == CSTR_EQUAL;
    }
    length_of(text, word).is_some()
}

/// How much of `text` is `word`, if it starts with it. An accent can make it longer.
pub(super) fn length_of(text: &[u16], word: &[u16]) -> Option<usize> {
    locate(text, word, FIND_STARTSWITH).map(|(_, length)| length)
}

pub(super) fn ends_with(text: &[u16], part: &[u16]) -> bool {
    locate(text, part, FIND_ENDSWITH).is_some()
}

pub(super) fn equal(text: &[u16], other: &[u16]) -> bool {
    starts(text, other, true)
}

/// The first place `part` is in `text`.
pub(super) fn find(text: &[u16], part: &[u16]) -> Option<(usize, usize)> {
    locate(text, part, FIND_FROMSTART).filter(|&(_, length)| length > 0)
}

fn locate(text: &[u16], part: &[u16], how: u32) -> Option<(usize, usize)> {
    if text.is_empty() || part.is_empty() {
        return None;
    }
    let mut length = 0;
    let at = unsafe {
        FindNLSStringEx(
            PCWSTR::null(),
            how | ALIKE.0,
            text,
            part,
            Some(&mut length),
            None,
            None,
            LPARAM(0),
        )
    };
    Some((usize::try_from(at).ok()?, length as usize))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each of these was asked of Windows' own search. See `super::windows`.
    #[test]
    fn words_are_found_where_explorer_finds_them() {
        let _apartment = crate::shell::Apartment::ole().unwrap();
        let breaker = Breaker::new().unwrap();
        let found = |name: &str, text: &str, whole| {
            let name: Vec<u16> = name.encode_utf16().collect();
            Term::new(text, &breaker).is_in(&name, whole, &breaker)
        };
        for (name, text) in [
            ("quarterly_report_v2.txt", "report"),
            ("quarterly_report_v2.txt", "REP"),
            ("under_score.txt", "score"),
            ("dot.name.txt", "name.txt"),
            ("2026报告.txt", "报告"),
            ("2026报告.txt", "告"),
            ("café menu.txt", "cafe"),
            ("cafe plain.txt", "café"),
            ("ＷＩＤＥ.txt", "wide"),
            ("łodz.txt", "lodz"),
            ("æon.txt", "aeon"),
            ("report(final).txt", "report[final]"),
        ] {
            assert!(found(name, text, false), "{text} in {name}");
        }
        for (name, text) in [
            ("airport.txt", "port"),
            ("camelCaseName.txt", "case"),
            ("レポート.txt", "ポート"),
        ] {
            assert!(!found(name, text, false), "{text} in {name}");
        }
        assert!(found("final report.md", "report final", true));
        assert!(!found("final report.md", "final rep", true));
        if unsafe { GetUserDefaultUILanguage() } == 0x409 {
            assert!(!found("costs $88.txt", "88", false));
            assert!(!found("a-b.txt", "b", false));
        }
    }
}
