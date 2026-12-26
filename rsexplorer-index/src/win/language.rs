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

/// What the tests ask of Windows about texts.
#[cfg(test)]
#[cfg(feature = "service")]
pub(crate) mod testing {
    use super::ALIKE;
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::Globalization::{
        EnumSystemLocalesEx, FIND_FROMSTART, FindNLSStringEx, U_FOLD_CASE_DEFAULT, UErrorCode, u_strFoldCase,
    };
    use windows::core::{BOOL, HSTRING, PCWSTR};

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// Every language of Windows, the ones with a second way to sort too.
    pub(crate) fn locales() -> Vec<String> {
        /// # Safety
        /// For `EnumSystemLocalesEx` to call, with the list that is given to it.
        unsafe extern "system" fn add(name: PCWSTR, _: u32, list: LPARAM) -> BOOL {
            // SAFETY: `list` is the vector given below, which nothing else touches during the call, and Windows gives
            // a name that ends in a NUL.
            unsafe {
                let list = &mut *(list.0 as *mut Vec<String>);
                list.push(name.to_string().unwrap());
            }
            true.into()
        }
        let mut all: Vec<String> = Vec::new();
        // SAFETY: `add` has the signature the call asks for, and `all` outlives the call.
        unsafe {
            EnumSystemLocalesEx(Some(add), 0, LPARAM(&raw mut all as isize), None).unwrap();
        }
        assert!(all.len() > 500, "{} languages", all.len());
        all.extend(
            [
                "de-DE_phoneb",
                "es-ES_tradnl",
                "hu-HU_technl",
                "ja-JP_radstr",
                "zh-CN_stroke",
                "zh-TW_pronun",
            ]
            .map(String::from),
        );
        all
    }

    /// What the program folds a pattern and a name to before it compares them (`fold_case` in its search).
    pub(crate) fn icu(text: &str) -> String {
        let text = units(text);
        let mut out = [0u16; 64];
        let mut status = UErrorCode(0);
        // SAFETY: both texts go with their lengths.
        let len = unsafe {
            u_strFoldCase(
                out.as_mut_ptr(),
                64,
                text.as_ptr(),
                i32::try_from(text.len()).unwrap(),
                U_FOLD_CASE_DEFAULT,
                &raw mut status,
            )
        };
        assert!(status.0 <= 0);
        String::from_utf16(&out[..usize::try_from(len).unwrap()]).unwrap()
    }

    /// Whether Windows finds `part` anywhere in `text` in the language `locale`, as the program asks it.
    pub(crate) fn finds(locale: &str, text: &str, part: &str) -> bool {
        // SAFETY: the texts go as slices, and the language's name outlives the call.
        unsafe {
            FindNLSStringEx(
                &HSTRING::from(locale),
                FIND_FROMSTART | ALIKE,
                &units(text),
                &units(part),
                None,
                None,
                None,
                LPARAM(0),
            ) >= 0
        }
    }
}
