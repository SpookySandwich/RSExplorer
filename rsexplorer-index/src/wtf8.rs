//! WTF-8, which is UTF-8 that can also hold unpaired UTF-16 surrogates. Windows allows a file name that isn't
//! valid UTF-16, and the index keeps every name in this form, so such a name comes back exactly. A valid name is
//! the same bytes as in UTF-8.
//!
//! The index writes WTF-8 itself rather than taking `OsStr::as_encoded_bytes`, whose format std leaves
//! unspecified, because it stores names in snapshots and sends them over the pipe.

#![forbid(unsafe_code)]
#![deny(clippy::indexing_slicing)]

use std::borrow::Cow;
use std::ffi::OsString;
use std::fmt::{self, Write};
use std::os::windows::ffi::OsStringExt;

/// A name in WTF-8.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Wtf8Buf(Vec<u8>);

impl Wtf8Buf {
    /// The name's WTF-8 bytes.
    pub(crate) fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// The name that the UTF-16 units spell, unpaired surrogates included.
impl FromIterator<u16> for Wtf8Buf {
    fn from_iter<I: IntoIterator<Item = u16>>(units: I) -> Wtf8Buf {
        let units = units.into_iter();
        // Room for an ASCII name, the usual one.
        let mut bytes = Vec::with_capacity(units.size_hint().0);
        push_wide(&mut bytes, units);
        Wtf8Buf(bytes)
    }
}

impl From<String> for Wtf8Buf {
    fn from(text: String) -> Wtf8Buf {
        Wtf8Buf(text.into_bytes())
    }
}

impl From<&str> for Wtf8Buf {
    fn from(text: &str) -> Wtf8Buf {
        Wtf8Buf(text.as_bytes().to_vec())
    }
}

impl PartialEq<str> for Wtf8Buf {
    fn eq(&self, text: &str) -> bool {
        self.0 == text.as_bytes()
    }
}

impl PartialEq<&str> for Wtf8Buf {
    fn eq(&self, text: &&str) -> bool {
        self.0 == text.as_bytes()
    }
}

/// Written as a `str` is, with each unpaired surrogate as an escape such as `\u{d800}`.
impl fmt::Debug for Wtf8Buf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_char('"')?;
        for point in Points(&self.0) {
            match point {
                Some(Point::Char('\'')) => f.write_char('\'')?,
                Some(Point::Char(c)) => write!(f, "{}", c.escape_debug())?,
                Some(Point::Surrogate(unit)) => write!(f, "\\u{{{unit:x}}}")?,
                None => f.write_char(char::REPLACEMENT_CHARACTER)?,
            }
        }
        f.write_char('"')
    }
}

/// Appends UTF-16 `units` to `out` in WTF-8.
pub(crate) fn push_wide(out: &mut Vec<u8>, units: impl IntoIterator<Item = u16>) {
    for unit in char::decode_utf16(units) {
        match unit {
            Ok(c) => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            Err(unpaired) => {
                // The three bytes UTF-8 would give it if it were a character, ED A0..BF 80..BF.
                let [low, high] = unpaired.unpaired_surrogate().to_le_bytes();
                out.extend_from_slice(&[
                    0xE0 | (high >> 4),
                    0x80 | ((high & 0x0F) << 2) | (low >> 6),
                    0x80 | (low & 0x3F),
                ]);
            }
        }
    }
}

/// WTF-8 `bytes` as text, with U+FFFD for each unpaired surrogate as `String::from_utf16_lossy` gives, and for
/// each byte that isn't WTF-8. Valid text is borrowed.
pub(crate) fn lossy(bytes: &[u8]) -> Cow<'_, str> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Cow::Borrowed(text),
        Err(_) => Cow::Owned(
            Points(bytes)
                .map(|point| match point {
                    Some(Point::Char(c)) => c,
                    Some(Point::Surrogate(_)) | None => char::REPLACEMENT_CHARACTER,
                })
                .collect(),
        ),
    }
}

/// WTF-8 `bytes` in UTF-16, or `None` when they aren't WTF-8.
pub(crate) fn to_wide(bytes: &[u8]) -> Option<Vec<u16>> {
    let mut units = Vec::with_capacity(bytes.len());
    let mut after_lead = false;
    for point in Points(bytes) {
        let point = point?;
        // WTF-8 writes a lead surrogate followed by a trail one as the character they make, in four bytes.
        if after_lead && matches!(point, Point::Surrogate(0xDC00..=0xDFFF)) {
            return None;
        }
        after_lead = matches!(point, Point::Surrogate(0xD800..=0xDBFF));
        point.push_to(&mut units);
    }
    Some(units)
}

/// The name that WTF-8 `bytes` spell, unpaired surrogates included, or `None` when they aren't WTF-8.
pub(crate) fn to_os_string(bytes: &[u8]) -> Option<OsString> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Some(OsString::from(text)),
        Err(_) => to_wide(bytes).map(|units| OsString::from_wide(&units)),
    }
}

/// Whether `bytes` are WTF-8.
pub(crate) fn is_wtf8(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok() || to_wide(bytes).is_some()
}

/// The longest start of WTF-8 `bytes` that is at most `max` bytes long and ends between two code points.
pub(crate) fn truncated(bytes: &[u8], max: usize) -> &[u8] {
    let mut end = bytes.len().min(max);
    while end > 0 && bytes.get(end).is_some_and(|&b| b & 0xC0 == 0x80) {
        end -= 1;
    }
    bytes.get(..end).unwrap_or_default()
}

/// A character, or a surrogate that isn't half of one.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Point {
    Char(char),
    Surrogate(u16),
}

impl Point {
    fn push_to(self, units: &mut Vec<u16>) {
        match self {
            Point::Char(c) => units.extend_from_slice(c.encode_utf16(&mut [0; 2])),
            Point::Surrogate(unit) => units.push(unit),
        }
    }
}

/// The code points of WTF-8 bytes in order, with `None` for each byte that doesn't start one.
struct Points<'a>(&'a [u8]);

impl Iterator for Points<'_> {
    type Item = Option<Point>;

    fn next(&mut self) -> Option<Option<Point>> {
        if self.0.is_empty() {
            return None;
        }
        let (point, len) = match first_point(self.0) {
            Some((point, len)) => (Some(point), len),
            None => (None, 1),
        };
        self.0 = self.0.get(len..).unwrap_or_default();
        Some(point)
    }
}

/// The code point `bytes` start with and its length, if they start with one. Each is checked as UTF-8 checks a
/// character, except that a surrogate is allowed.
fn first_point(bytes: &[u8]) -> Option<(Point, usize)> {
    let &lead = bytes.first()?;
    let (len, least, bits) = match lead {
        0x00..=0x7F => return Some((Point::Char(char::from(lead)), 1)),
        0xC2..=0xDF => (2, 0x80, lead & 0x1F),
        0xE0..=0xEF => (3, 0x800, lead & 0x0F),
        0xF0..=0xF4 => (4, 0x1_0000, lead & 0x07),
        _ => return None,
    };
    let mut code = u32::from(bits);
    for &byte in bytes.get(1..len)? {
        if byte & 0xC0 != 0x80 {
            return None;
        }
        code = (code << 6) | u32::from(byte & 0x3F);
    }
    if code < least {
        return None;
    }
    match char::from_u32(code) {
        Some(c) => Some((Point::Char(c), len)),
        // Past U+10FFFF there's no character and no surrogate, and `try_from` fails.
        None => u16::try_from(code).ok().map(|unit| (Point::Surrogate(unit), len)),
    }
}
