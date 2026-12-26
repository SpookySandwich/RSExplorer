//! The language text is laid out for.
//!
//! Chinese, Japanese and Korean share code points that each writes in its own
//! way, and DirectWrite picks the substitute font by the locale of the text.
//! Upstream always passes the region's locale. Where the interface itself is
//! in one of these languages, that language decides instead, as it does in
//! Windows' own controls, whatever the region formats dates like.

use windows::{
    Win32::{
        Globalization::{
            GetThreadPreferredUILanguages, GetUserDefaultLocaleName, MUI_LANGUAGE_NAME,
            MUI_MERGE_SYSTEM_FALLBACK, MUI_MERGE_USER_FALLBACK,
        },
        System::SystemServices::LOCALE_NAME_MAX_LENGTH,
    },
    core::{HSTRING, PWSTR},
};

pub(crate) fn name() -> HSTRING {
    interface_language()
        .filter(|tag| shares_characters(tag))
        .map_or_else(region, |tag| HSTRING::from(tag.as_str()))
}

fn shares_characters(tag: &str) -> bool {
    let language = tag.split('-').next().unwrap_or_default();
    ["zh", "ja", "ko"]
        .iter()
        .any(|known| language.eq_ignore_ascii_case(known))
}

fn region() -> HSTRING {
    let mut locale = [0u16; LOCALE_NAME_MAX_LENGTH as usize];
    unsafe { GetUserDefaultLocaleName(&mut locale) };
    let end = locale.iter().position(|&unit| unit == 0).unwrap_or(0);
    HSTRING::from_wide(&locale[..end])
}

/// The first language this process shows, its own preference included.
fn interface_language() -> Option<String> {
    let mut count = 0;
    let mut units = [0u16; 1024];
    let mut size = units.len() as u32;
    unsafe {
        GetThreadPreferredUILanguages(
            MUI_LANGUAGE_NAME | MUI_MERGE_USER_FALLBACK | MUI_MERGE_SYSTEM_FALLBACK,
            &mut count,
            Some(PWSTR(units.as_mut_ptr())),
            &mut size,
        )
    }
    .ok()?;
    let end = units.iter().position(|&unit| unit == 0)?;
    (end > 0).then(|| String::from_utf16_lossy(&units[..end]))
}

#[cfg(test)]
mod tests {
    use super::shares_characters;

    #[test]
    fn only_languages_that_share_characters_override_the_region() {
        for tag in ["zh-CN", "zh-Hant-TW", "ja-JP", "ko", "JA"] {
            assert!(shares_characters(tag), "{tag}");
        }
        for tag in ["en-US", "de", "zha-CN", ""] {
            assert!(!shares_characters(tag), "{tag}");
        }
    }
}
