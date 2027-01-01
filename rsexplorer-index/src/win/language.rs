//! Windows' comparison of texts, as the program matches names with it.

use crate::fold;
use std::sync::OnceLock;
use windows::Win32::Foundation::LPARAM;
use windows::Win32::Globalization::{
    LCMAP_SORTKEY, LCMapStringEx, NORM_IGNORECASE, NORM_IGNOREKANATYPE, NORM_IGNORENONSPACE, NORM_IGNOREWIDTH,
};
use windows::core::PCWSTR;

/// What the comparison passes over: case, accents, and the width and sort of kana.
const ALIKE: u32 = NORM_IGNORECASE.0 | NORM_IGNORENONSPACE.0 | NORM_IGNOREWIDTH.0 | NORM_IGNOREKANATYPE.0;

/// The sort key of `text` in a language, or in the user's own when `locale` is `None`: texts that Windows takes as
/// the same have the same one. `None` for a text that says nothing in that language, such as a lone accent.
pub(crate) fn sort_key(locale: Option<&str>, text: &str) -> fold::Key {
    let units: Vec<u16> = text.encode_utf16().collect();
    let locale = locale.map(super::wide);
    let name = locale.as_ref().map_or(PCWSTR::null(), |name| PCWSTR(name.as_ptr()));
    // A sort key is a string of bytes. The call counts this buffer's units as bytes, so it uses half of it.
    let mut key = [0u16; 1024];
    // SAFETY: `name` is null or ends in a NUL and outlives the call, and both texts go as slices.
    let len = unsafe {
        LCMapStringEx(
            name,
            LCMAP_SORTKEY | ALIKE,
            &units,
            Some(&mut key),
            None,
            None,
            LPARAM(0),
        )
    };
    let len = usize::try_from(len).ok().filter(|&len| len > 0)?;
    let bytes: Vec<u8> = key.iter().flat_map(|unit| unit.to_le_bytes()).take(len).collect();
    // What the letters weigh comes before the first 1.
    (bytes.first() != Some(&1)).then_some(bytes)
}

/// Whether the index can rule out names by their text in the user's language. Windows is asked once.
pub(crate) fn is_known() -> bool {
    static KNOWN: OnceLock<bool> = OnceLock::new();
    *KNOWN.get_or_init(|| fold::holds(|text| sort_key(None, text)))
}
