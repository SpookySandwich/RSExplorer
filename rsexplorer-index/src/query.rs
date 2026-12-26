//! Matching names, sizes and dates against what a search asks ([`Test`]).
//!
//! Names are matched as UTF-8 bytes. ASCII names, the vast majority, are compared where they are. The index keeps
//! a folded copy (fold.rs) of every other name, so matching never allocates for them.

#![forbid(unsafe_code)]

use crate::wanted::Test;
use crate::{fold, rough};
use std::collections::HashSet;

/// Names are at most 255 UTF-16 units, so they have no more characters than this.
const MAX_NAME: usize = 256;

/// The most conditions one search may have. The program needs a few.
const MAX_TESTS: usize = 256;

/// The most extensions one search may name. Windows knows about a thousand in all.
const MAX_EXTENSIONS: usize = 8192;

/// The longest text a condition may hold, in bytes. No name is longer.
const MAX_TEXT: usize = 4 * MAX_NAME;

/// A name as the index holds it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Name<'n> {
    /// The name itself, in WTF-8.
    pub bytes: &'n [u8],
    /// Its folded form, when it isn't ASCII.
    pub folded: Option<&'n [u8]>,
    /// It holds a character that fold.rs doesn't know, so its name never rules it out.
    pub loose: bool,
}

/// A file or folder under one of its names.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Item<'n> {
    pub name: Name<'n>,
    pub dir: bool,
    /// The class of its size (`rough::size`).
    pub size: u8,
    /// The day it was last changed (`rough::day`).
    pub day: u16,
    /// Its folder may tell another size or date, so neither rules it out.
    pub unsure: bool,
}

/// A [`Test`] made ready to look at millions of names.
#[derive(Debug)]
pub(crate) enum Matcher {
    All(Vec<Matcher>),
    Any(Vec<Matcher>),
    Holds(Holds),
    Like(Like),
    Extension {
        ascii: HashSet<Box<[u8]>>,
        folded: HashSet<Box<[u8]>>,
    },
    Kind {
        dir: bool,
    },
    /// Classes of sizes, both ends included.
    Size(u8, u8),
    /// Days, both ends included.
    Modified(u16, u16),
}

/// A text that a name must hold.
#[derive(Debug)]
pub(crate) struct Holds {
    /// What an ASCII name must hold as it is, in lowercase. Without it the name is folded first.
    literal: Option<Box<[u8]>>,
    folded: Box<[u8]>,
}

/// A pattern that a name must be.
#[derive(Debug)]
pub(crate) struct Like {
    literal: Option<Glob>,
    folded: Glob,
}

/// The conditions left to read, so that a request can't ask for more work than a search is worth.
struct Budget {
    tests: usize,
    extensions: usize,
}

impl Matcher {
    /// `None` for a test that is larger than any the program asks.
    pub(crate) fn new(test: &Test) -> Option<Matcher> {
        Matcher::within(
            test,
            &mut Budget {
                tests: MAX_TESTS,
                extensions: MAX_EXTENSIONS,
            },
        )
    }

    fn within(test: &Test, budget: &mut Budget) -> Option<Matcher> {
        budget.tests = budget.tests.checked_sub(1)?;
        let mut each = |tests: &[Test]| -> Option<Vec<Matcher>> {
            tests.iter().map(|test| Matcher::within(test, budget)).collect()
        };
        let short = |text: &String| text.len() <= MAX_TEXT;
        let bytes = |text: String| text.into_bytes().into_boxed_slice();
        Some(match test {
            Test::All(tests) => Matcher::All(each(tests)?),
            Test::Any(tests) => Matcher::Any(each(tests)?),
            Test::Word(text) | Test::Text(text) if short(text) => Matcher::Holds(Holds {
                literal: (matches!(test, Test::Word(_)) && text.is_ascii()).then(|| bytes(text.to_ascii_lowercase())),
                folded: bytes(fold::needle(text)),
            }),
            Test::Like(text) if short(text) => Matcher::Like(Like {
                literal: text.is_ascii().then(|| Glob::for_name(&text.to_ascii_lowercase())),
                folded: Glob::for_name(&fold::pattern(text)),
            }),
            Test::Extension(list) => {
                budget.extensions = budget.extensions.checked_sub(list.len())?;
                if !list.iter().all(short) {
                    return None;
                }
                Matcher::Extension {
                    ascii: list.iter().map(|text| bytes(text.to_ascii_lowercase())).collect(),
                    folded: list.iter().filter_map(|text| fold::name(text).map(bytes)).collect(),
                }
            }
            Test::File => Matcher::Kind { dir: false },
            Test::Folder => Matcher::Kind { dir: true },
            &Test::Size(least, most) => Matcher::Size(rough::size(least), rough::size(most)),
            &Test::Modified(first, last) => Matcher::Modified(rough::day(first), rough::day(last)),
            Test::Word(_) | Test::Text(_) | Test::Like(_) => return None,
        })
    }

    /// Whether the item may be wanted. `scratch` is only room to work in, kept from one name to the next.
    pub(crate) fn accepts(&self, item: &Item<'_>, scratch: &mut String) -> bool {
        match self {
            Matcher::All(tests) => tests.iter().all(|test| test.accepts(item, scratch)),
            Matcher::Any(tests) => tests.iter().any(|test| test.accepts(item, scratch)),
            Matcher::Holds(holds) => holds.accepts(item.name, scratch),
            Matcher::Like(like) => like.accepts(item.name, scratch),
            Matcher::Extension { ascii, folded } => extension(item.name, ascii, folded, scratch),
            Matcher::Kind { dir } => item.dir == *dir,
            Matcher::Size(least, most) => !item.dir && (item.unsure || (*least..=*most).contains(&item.size)),
            Matcher::Modified(first, last) => item.unsure || (*first..=*last).contains(&item.day),
        }
    }
}

impl Holds {
    fn accepts(&self, name: Name<'_>, scratch: &mut String) -> bool {
        if name.loose {
            return true;
        }
        if let Some(folded) = name.folded {
            return memchr::memmem::find(folded, &self.folded).is_some();
        }
        match &self.literal {
            Some(literal) => contains_ascii(name.bytes, literal),
            // Folding keeps an ASCII name ASCII.
            None => {
                self.folded.is_ascii() && {
                    fold::ascii_into(name.bytes, scratch);
                    memchr::memmem::find(scratch.as_bytes(), &self.folded).is_some()
                }
            }
        }
    }
}

impl Like {
    fn accepts(&self, name: Name<'_>, scratch: &mut String) -> bool {
        if name.loose {
            return true;
        }
        if let Some(folded) = name.folded {
            return self.folded.matches(folded);
        }
        match &self.literal {
            Some(literal) => literal.matches(name.bytes),
            None => {
                fold::ascii_into(name.bytes, scratch);
                self.folded.matches(scratch.as_bytes())
            }
        }
    }
}

/// Whether what is after the name's last dot is in the set for names of its sort.
fn extension(name: Name<'_>, ascii: &HashSet<Box<[u8]>>, folded: &HashSet<Box<[u8]>>, scratch: &mut String) -> bool {
    if name.loose {
        return true;
    }
    let text = name.folded.unwrap_or(name.bytes);
    let Some(dot) = memchr::memrchr(b'.', text) else {
        return false;
    };
    let text = text.get(dot + 1..).unwrap_or_default();
    if name.folded.is_some() {
        return folded.contains(text);
    }
    scratch.clear();
    scratch.extend(text.iter().map(|b| char::from(b.to_ascii_lowercase())));
    ascii.contains(scratch.as_bytes())
}
#[derive(Debug, Clone, Copy, PartialEq)]
enum Token<T> {
    /// `*`: any run of characters, none included.
    Star,
    /// `?`: exactly one character.
    One,
    Lit(T),
}

/// A whole-name glob (`*` and `?`; every other character is literal), case-insensitive.
#[derive(Debug, Clone)]
struct Glob(Pattern);

/// What a glob asks of a name, in lowercase. Most exclusions and many typed patterns only compare text, which costs
/// far less than a walk over the name's characters.
#[derive(Debug, Clone)]
enum Pattern {
    /// `node_modules`: the whole name.
    Name(String),
    /// `*.pdf`: the end of the name.
    Ending(String),
    /// `*draft*`: any part of the name.
    Holding(String),
    /// Any other, for `glob`, and the fewest characters it can match.
    Other { tokens: Vec<Token<char>>, fewest: usize },
    /// It asks for more than the longest text it is matched against holds, so it never matches.
    Never,
}

impl Glob {
    /// Compiles `pattern`, which is in lowercase.
    #[cfg(test)]
    fn new(pattern: &str) -> Self {
        Self::bounded(pattern, usize::MAX)
    }

    /// [`Glob::new`] for a pattern matched against a name, which is at most [`MAX_NAME`] characters, folded to at
    /// most four times as many: one asking for more can never match, and is not walked for every name.
    fn for_name(pattern: &str) -> Self {
        Self::bounded(pattern, 4 * MAX_NAME)
    }

    /// Compiles `pattern`, matched against text of at most `most` characters.
    fn bounded(pattern: &str, most: usize) -> Self {
        let pattern = pattern.to_owned();
        let plain = |text: &&str| !text.contains(['*', '?']);
        let after_star = pattern.strip_prefix('*');
        let between_stars = after_star.and_then(|rest| rest.strip_suffix('*'));
        Glob(if plain(&pattern.as_str()) {
            Pattern::Name(pattern)
        } else if let Some(text) = after_star.filter(plain) {
            Pattern::Ending(text.into())
        } else if let Some(text) = between_stars.filter(plain) {
            Pattern::Holding(text.into())
        } else {
            let fewest = pattern.chars().filter(|&c| c != '*').count();
            if fewest > most {
                Pattern::Never
            } else {
                Pattern::Other {
                    tokens: tokens(&pattern),
                    fewest,
                }
            }
        })
    }

    /// Whether it matches all of `lower`, a name in lowercase or in ASCII of any case.
    fn matches(&self, lower: &[u8]) -> bool {
        match &self.0 {
            Pattern::Name(text) => lower.eq_ignore_ascii_case(text.as_bytes()),
            Pattern::Ending(text) => lower
                .len()
                .checked_sub(text.len())
                .is_some_and(|start| lower[start..].eq_ignore_ascii_case(text.as_bytes())),
            Pattern::Holding(text) => contains_ascii(lower, text.as_bytes()),
            Pattern::Other { tokens, fewest } => lower.len() >= *fewest && glob(tokens, lower),
            Pattern::Never => false,
        }
    }
}

/// UTF-8 width of the character starting with `lead`.
fn char_width(lead: u8) -> usize {
    match lead {
        0xF0..=0xF7 => 4,
        0xE0..=0xEF => 3,
        0xC0..=0xDF => 2,
        _ => 1,
    }
}

/// The tokens of `pattern`, a folded glob, with each run of stars as one: a star takes as many characters as the
/// text has left, so a second one after it asks for nothing more.
fn tokens(pattern: &str) -> Vec<Token<char>> {
    let mut tokens = Vec::new();
    for c in pattern.chars() {
        match c {
            '*' if matches!(tokens.last(), Some(Token::Star)) => {}
            '*' => tokens.push(Token::Star),
            '?' => tokens.push(Token::One),
            c => tokens.push(Token::Lit(c)),
        }
    }
    tokens
}

/// Counts one comparison of the glob matchers, for the tests that hold them to a bound.
fn step() {
    #[cfg(test)]
    STEPS.with(|steps| steps.set(steps.get() + 1));
}

#[cfg(test)]
thread_local! {
    /// The comparisons the glob matchers made.
    static STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Bytes `c` takes at the start of `rest`, if it's there.
fn literal(c: char, rest: &[u8]) -> Option<usize> {
    step();
    if c.is_ascii() {
        (rest.first()?.to_ascii_lowercase() == c as u8).then_some(1)
    } else {
        let mut buf = [0; 4];
        let encoded = c.encode_utf8(&mut buf).as_bytes();
        rest.starts_with(encoded).then_some(encoded.len())
    }
}

/// Bytes `c` takes at the end of `text`, if it's there.
fn literal_back(c: char, text: &[u8]) -> Option<usize> {
    step();
    if c.is_ascii() {
        (text.last()?.to_ascii_lowercase() == c as u8).then_some(1)
    } else {
        let mut buf = [0; 4];
        let encoded = c.encode_utf8(&mut buf).as_bytes();
        text.ends_with(encoded).then_some(encoded.len())
    }
}

/// Bytes the last character of `text` takes, if there is one.
fn last_char_len(text: &[u8]) -> Option<usize> {
    let mut start = text.len().checked_sub(1)?;
    while start > 0 && text[start] & 0xC0 == 0x80 {
        start -= 1;
    }
    Some(text.len() - start)
}

/// Bytes the segment `tokens` takes at the start of `text`, if it's there.
fn segment_at(tokens: &[Token<char>], text: &[u8]) -> Option<usize> {
    let mut at = 0;
    for token in tokens {
        at += match token {
            Token::Lit(c) => literal(*c, text.get(at..)?)?,
            Token::One => char_width(*text.get(at)?),
            Token::Star => return None,
        };
    }
    Some(at)
}

/// Where the segment `tokens` starts when it ends at the end of `text`, if it's there.
fn segment_ending(tokens: &[Token<char>], text: &[u8]) -> Option<usize> {
    let mut end = text.len();
    for token in tokens.iter().rev() {
        end -= match token {
            Token::Lit(c) => literal_back(*c, &text[..end])?,
            Token::One => last_char_len(&text[..end])?,
            Token::Star => return None,
        };
    }
    Some(end)
}

/// The end of the earliest match of the segment `tokens` in `text[from..to]`. The earliest leaves the most room
/// for the segments after it, so it is the one to take.
fn find_segment(tokens: &[Token<char>], text: &[u8], from: usize, to: usize) -> Option<usize> {
    let mut at = from;
    while at < to {
        if let Some(taken) = segment_at(tokens, &text[at..to]) {
            return Some(at + taken);
        }
        at += char_width(text[at]);
    }
    None
}

/// Matches `pattern`, a folded glob whose runs of stars are one token, against `text`.
///
/// The stars split it into segments, matched in order: the first at the start when the pattern starts with a
/// literal, the last at the end when it ends with one, and the rest each as early as it can be. However long the
/// name and the pattern, no byte is walked back over, where backtracking to the last star compares them again and
/// again, up to the product of the two lengths. ASCII letters in `text` compare case-insensitively, because the
/// pattern is lowercase, so ASCII names need no folded copy.
fn glob(pattern: &[Token<char>], text: &[u8]) -> bool {
    let star = |token: &Token<char>| matches!(token, Token::Star);
    let Some(first) = pattern.iter().position(star) else {
        return segment_at(pattern, text) == Some(text.len());
    };
    let last = pattern.iter().rposition(star).unwrap_or(first);
    let (mut from, mut to) = (0, text.len());
    if first > 0 {
        let Some(taken) = segment_at(&pattern[..first], text) else {
            return false;
        };
        from = taken;
    }
    if last + 1 < pattern.len() {
        let Some(start) = segment_ending(&pattern[last + 1..], &text[from..]) else {
            return false;
        };
        to = from + start;
    }
    // The first and the last segments must not share text: what is between them is the stars' to match.
    if from > to {
        return false;
    }
    let mut at = from;
    for segment in pattern[first..=last].split(star) {
        if segment.is_empty() {
            continue;
        }
        let Some(end) = find_segment(segment, text, at, to) else {
            return false;
        };
        at = end;
    }
    true
}

/// The classic wildcard walk, kept as what [`glob`] is checked against: it backtracks only to the last star, and
/// is never worse than the product of the lengths.
#[cfg(test)]
fn glob_walk(pattern: &[Token<char>], text: &[u8]) -> bool {
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        step();
        match pattern.get(p) {
            Some(Token::Star) => {
                star = Some((p, t));
                p += 1;
                continue;
            }
            Some(Token::One) => {
                p += 1;
                t += char_width(text[t]);
                continue;
            }
            Some(&Token::Lit(c)) => {
                if let Some(n) = literal(c, &text[t..]) {
                    p += 1;
                    t += n;
                    continue;
                }
            }
            None => {}
        }
        match star {
            // Let the last star swallow one more character and try again from there.
            Some((sp, st)) => {
                let st = st + char_width(text[st]);
                star = Some((sp, st));
                p = sp + 1;
                t = st;
            }
            None => return false,
        }
    }
    pattern[p..].iter().all(|t| matches!(t, Token::Star))
}

/// Whether `hay` contains `needle` (lowercase), ignoring ASCII case.
fn contains_ascii(hay: &[u8], needle: &[u8]) -> bool {
    let Some((&first, rest)) = needle.split_first() else {
        return true;
    };
    if needle.len() > hay.len() {
        return false;
    }
    let upper = first.to_ascii_uppercase();
    let last = hay.len() - needle.len();
    let mut from = 0;
    while from <= last {
        let window = &hay[from..=last];
        let found = if upper == first {
            memchr::memchr(first, window)
        } else {
            memchr::memchr2(first, upper, window)
        };
        let Some(at) = found.map(|i| from + i) else {
            return false;
        };
        if hay[at + 1..at + needle.len()].eq_ignore_ascii_case(rest) {
            return true;
        }
        from = at + 1;
    }
    false
}

#[cfg(test)]
pub(crate) mod tests;
