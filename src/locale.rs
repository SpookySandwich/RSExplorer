//! The words RSExplorer shows, in the language Windows is displayed in.
//!
//! Explorer's own labels are read from Windows, which has them in every
//! language it supports. `locales` holds the words Windows has no string for.
//! Language follows the Windows display language, and like Explorer's it is
//! settled when the process starts.

use std::{fmt::Display, sync::OnceLock};

include!(concat!(env!("OUT_DIR"), "/locale.rs"));

/// Shows another language than Windows does, such as `ja` or `zh-CN`, to test a translation.
/// Labels that come from Windows also need that language installed. Dates are then written as that
/// language's own region does.
const OVERRIDE: &str = "RSEXPLORER_LANGUAGE";

#[derive(Clone, Copy)]
enum Language {
    English,
    /// RSExplorer's messages are translated, and Windows supplies the rest.
    Translated(&'static [&'static str; COUNT]),
    /// Windows supplies its own labels. RSExplorer's messages stay in English.
    Windows,
}

impl Language {
    fn named(tag: &str) -> Self {
        let tag = tag.to_ascii_lowercase();
        let mut parts = tag.split('-');
        match parts.next().unwrap_or_default() {
            "" | "en" => Self::English,
            "zh" if parts.any(|part| matches!(part, "hant" | "tw" | "hk" | "mo")) => {
                Self::Translated(&TRADITIONAL_CHINESE)
            }
            "zh" => Self::Translated(&SIMPLIFIED_CHINESE),
            "ja" => Self::Translated(&JAPANESE),
            "ko" => Self::Translated(&KOREAN),
            _ => Self::Windows,
        }
    }

    fn current() -> Self {
        static LANGUAGE: OnceLock<Language> = OnceLock::new();
        *LANGUAGE.get_or_init(|| Self::named(tag()))
    }
}

/// The display language, or the one asked for in its place.
fn tag() -> &'static str {
    static TAG: OnceLock<String> = OnceLock::new();
    TAG.get_or_init(|| {
        // A tag also names cache files, so take nothing else from the environment.
        let plain = |tag: &String| {
            !tag.is_empty() && tag.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        };
        match std::env::var(OVERRIDE).ok().filter(plain) {
            Some(tag) => {
                crate::shell::strings::prefer(&tag);
                tag
            }
            None => crate::shell::strings::display_language(),
        }
    })
}

/// Where dates and times are written as in: the user's own region, whatever the language shown, as in
/// Explorer. Only a language asked for in Windows' place brings its own.
pub(crate) fn region() -> Option<&'static windows::core::HSTRING> {
    static REGION: OnceLock<Option<windows::core::HSTRING>> = OnceLock::new();
    REGION
        .get_or_init(|| std::env::var_os(OVERRIDE).map(|_| windows::core::HSTRING::from(tag())))
        .as_ref()
}

/// The region whose order names are sorted in. Windows' own order of names is that of the user's
/// region: Chinese by its sound in China, by its strokes in Taiwan.
pub(crate) fn sorting() -> &'static windows::core::HSTRING {
    use windows::{
        Win32::Globalization::{GetUserDefaultLocaleName, ResolveLocaleName},
        core::HSTRING,
    };
    static SORTING: OnceLock<HSTRING> = OnceLock::new();
    SORTING.get_or_init(|| {
        // The longest name of a locale, with its end.
        let mut name = [0u16; 85];
        let length = match region() {
            // A language alone, such as `ja`, stands for its first region.
            Some(tag) => unsafe { ResolveLocaleName(tag, Some(&mut name)) },
            None => unsafe { GetUserDefaultLocaleName(&mut name) },
        };
        HSTRING::from_wide(&name[..usize::try_from(length).unwrap_or(0).max(1) - 1])
    })
}

/// The file a cache of shown names is kept in. Names saved in one language must
/// not come back after Windows is switched to another.
pub(crate) fn cache_file(name: &str) -> String {
    match (Language::current(), name.rsplit_once('.')) {
        (Language::English, _) | (_, None) => name.to_owned(),
        (_, Some((stem, extension))) => format!("{stem}.{}.{extension}", tag()),
    }
}

/// Settle the language before a window or a worker asks Windows for text.
/// Only languages without a translation of ours need the slower named strings
/// for the first frame, so those are read ahead of it.
pub(crate) fn init() {
    if matches!(Language::current(), Language::Windows) {
        std::thread::spawn(|| tr(Text::Sort));
    }
}

/// The words for `text`. They last as long as the process, so a label can be
/// kept or compared like a literal.
pub(crate) fn tr(text: Text) -> &'static str {
    static WORDS: [OnceLock<&'static str>; COUNT] = [const { OnceLock::new() }; COUNT];
    let index = text as usize;
    let english = ENGLISH[index];
    let own = match Language::current() {
        Language::English => return english,
        Language::Translated(words) => words[index],
        Language::Windows => "",
    };
    if !own.is_empty() {
        return own;
    }
    WORDS[index].get_or_init(|| {
        from_windows(text).map_or(english, |words| Box::leak(words.into_boxed_str()))
    })
}

/// Windows' own words for `text`, if it has them.
fn from_windows(text: Text) -> Option<String> {
    const NAME: &str = "RSExplorer";
    const FILE_EXPLORER: &str = "explorerframe,726";
    let english = ENGLISH[text as usize];
    let mut words = crate::shell::strings::read(WINDOWS[text as usize])?;
    // Explorer's window titles end in its own name.
    if english.contains(NAME) {
        let explorer = crate::shell::strings::read(FILE_EXPLORER)?;
        if !words.contains(&explorer) {
            return None;
        }
        words = words.replace(&explorer, NAME);
    }
    adapt(&words, english)
}

/// The words a layout copied from Explorer was measured with.
pub(crate) fn english(text: Text) -> &'static str {
    ENGLISH[text as usize]
}

/// The words for `text` with {0}, {1}… replaced by `values`.
pub(crate) fn trf(text: Text, values: &[&dyn Display]) -> String {
    fill(tr(text), values)
}

fn fill(words: &str, values: &[&dyn Display]) -> String {
    use std::fmt::Write as _;
    let mut result = String::with_capacity(words.len() + 16);
    let mut rest = words;
    while let Some(at) = rest.find('{') {
        result.push_str(&rest[..at]);
        let mut chars = rest[at + 1..].chars();
        let value = chars
            .next()
            .and_then(|c| c.to_digit(10))
            .and_then(|n| values.get(n as usize));
        match value {
            Some(value) if chars.next() == Some('}') => {
                let _ = write!(result, "{value}");
                rest = &rest[at + 3..];
            }
            _ => {
                result.push('{');
                rest = &rest[at + 1..];
            }
        }
    }
    result.push_str(rest);
    result
}

/// A label without its access key: `&Copy`, `复制(&C)` and `Save && close` read
/// Copy, 复制 and Save & close. Also returns the key.
pub(crate) fn plain_label(source: &str) -> (String, Option<char>) {
    let chars: Vec<char> = source.chars().collect();
    let mut label = String::with_capacity(source.len());
    let mut access = None;
    let mut i = 0;
    while i < chars.len() {
        match chars[i..] {
            ['(', '&', key, ')', ..] if key != '&' => {
                access.get_or_insert(key);
                i += 4;
            }
            ['&', '&', ..] => {
                label.push('&');
                i += 2;
            }
            ['&', key, ..] => {
                if key.is_alphabetic() {
                    access.get_or_insert(key);
                }
                i += 1;
            }
            ['&'] => i += 1,
            [c, ..] => {
                label.push(c);
                i += 1;
            }
            [] => break,
        }
    }
    (label, access)
}

/// Windows writes a menu's access key as `&Copy` or `复制(&C)`, and a value as
/// `%1`, `%s`, `%1!d!` or `{0:N0}`. Bring those to the plain label and {0} used
/// here. Text whose values do not line up with the English is refused.
fn adapt(words: &str, english: &str) -> Option<String> {
    let words = words
        // Several Chinese strings carry zero-width spaces.
        .replace('\u{200b}', "")
        // The template of a new shortcut's file name.
        .replace(" ().lnk", "");
    // "Close tab (Ctrl+W)" is also the only place some buttons' names are kept.
    let words = if english.ends_with(')') {
        words.as_str()
    } else {
        crate::shell::commands::without_shortcut(&words)
    };
    let chars: Vec<char> = plain_label(words).0.chars().collect();
    let single = english.matches('{').count() == 1;
    let takes_values = english.contains('{');
    let mut result = String::with_capacity(words.len());
    let mut next = 0;
    let put = |result: &mut String, index: usize| {
        let index = if single { 0 } else { index };
        result.push_str(&format!("{{{index}}}"));
    };
    let mut i = 0;
    while i < chars.len() {
        match chars[i..] {
            ['%', '%', ..] if takes_values => {
                result.push('%');
                i += 2;
            }
            ['%', c, ..] if takes_values && c.is_ascii_alphanumeric() => {
                i += 1;
                if let Some(digit) = c.to_digit(10) {
                    put(&mut result, (digit as usize).checked_sub(1)?);
                    i += 1;
                    if chars.get(i) == Some(&'!') {
                        i += chars[i + 1..].iter().position(|&c| c == '!')? + 2;
                    }
                } else {
                    // printf style: optional size letters, then the kind.
                    while chars.get(i).is_some_and(|c| matches!(c, 'l' | 'w' | 'I')) {
                        i += 1;
                    }
                    if !matches!(chars.get(i), Some('s' | 'd' | 'u')) {
                        return None;
                    }
                    i += 1;
                    put(&mut result, next);
                    next += 1;
                }
            }
            ['{', c, ..] if takes_values && c.is_ascii_digit() => {
                put(&mut result, c.to_digit(10)? as usize);
                i += chars[i..].iter().position(|&c| c == '}')? + 1;
            }
            [c, ..] => {
                result.push(c);
                i += 1;
            }
            [] => break,
        }
    }
    let values = |text: &str| {
        let mut found: Vec<_> = text.split('{').skip(1).map(|s| s.chars().next()).collect();
        found.sort_unstable();
        found.dedup();
        found
    };
    let result = result.trim();
    (!result.is_empty() && values(result) == values(english)).then(|| result.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_labels_lose_access_keys_and_markers() {
        assert_eq!(adapt("Extrac&t All...", "x").unwrap(), "Extract All...");
        assert_eq!(adapt("复制文件地址(&A)", "x").unwrap(), "复制文件地址");
        assert_eq!(adapt("全部解压缩(&T)...", "x").unwrap(), "全部解压缩...");
        assert_eq!(adapt("递增\u{200b}\u{200b}", "x").unwrap(), "递增");
        assert_eq!(adapt("Save && close", "x").unwrap(), "Save & close");
        assert_eq!(adapt("  ", "x"), None);
        assert_eq!(plain_label("快捷方式(&S)"), ("快捷方式".into(), Some('S')));
        assert_eq!(plain_label("R&&D (&&)"), ("R&D (&)".into(), None));
    }

    #[test]
    fn windows_values_become_placeholders() {
        let one = |s| adapt(s, "{0} items").unwrap();
        assert_eq!(one("%1!d! 个项目"), "{0} 个项目");
        assert_eq!(one("%s items"), "{0} items");
        assert_eq!(one("%lu pixels"), "{0} pixels");
        // The location dialog puts the path second and never uses the first.
        assert_eq!(one("%2!ls! is unavailable"), "{0} is unavailable");
        assert_eq!(one("%s - 快捷方式 ().lnk"), "{0} - 快捷方式");
        let two = |s| adapt(s, "{0}% - {1}% free");
        assert_eq!(two("%d%% - %d%% 可用").unwrap(), "{0}% - {1}% 可用");
        assert_eq!(two("%2, %1").unwrap(), "{1}, {0}");
        assert_eq!(two("only %1"), None);
    }

    #[test]
    fn values_fill_in_the_order_a_language_wants() {
        assert_eq!(fill("{1}: {0} {0}", &[&1, &"a"]), "a: 1 1");
        // A file name with braces is not another placeholder.
        assert_eq!(fill("Open {0}", &[&"{1}.txt"]), "Open {1}.txt");
        assert_eq!(fill("{x} {9}", &[&1]), "{x} {9}");
    }

    #[test]
    fn tags_choose_a_translation() {
        let table = |tag| match Language::named(tag) {
            Language::Translated(words) => Some(words.as_ptr()),
            _ => None,
        };
        for tag in ["zh-CN", "zh-Hans-SG", "zh"] {
            assert_eq!(table(tag), Some(SIMPLIFIED_CHINESE.as_ptr()));
        }
        for tag in ["zh-TW", "zh-Hant-HK", "ZH-HK"] {
            assert_eq!(table(tag), Some(TRADITIONAL_CHINESE.as_ptr()));
        }
        assert_eq!(table("ja-JP"), Some(JAPANESE.as_ptr()));
        assert_eq!(table("ko-KR"), Some(KOREAN.as_ptr()));
        assert!(matches!(Language::named("en-GB"), Language::English));
        assert!(matches!(Language::named("fr-FR"), Language::Windows));
    }

    /// The ids in windows.toml are only as good as this check: each must still
    /// name the string it is meant to. Needs English: it compares Windows' words with ours.
    #[test]
    fn windows_still_has_the_strings_we_name() {
        if !tag().starts_with("en") {
            return;
        }
        // Labels whose English differs from ours on purpose.
        let reworded = [
            Text::ExpandToCurrent,
            Text::NoItems,
            Text::InTheFuture,
            Text::SetDesktopBackground,
            Text::Restore,
            Text::RestoreSelectedMenu,
        ];
        let plain = |s: &str| {
            s.to_lowercase()
                .replace('…', "")
                .replace([' ', '.', '\t', '\u{200e}'], "")
        };
        let mut wrong = Vec::new();
        for text in ALL {
            let (source, english) = (WINDOWS[text as usize], ENGLISH[text as usize]);
            if source.is_empty() {
                continue;
            }
            match from_windows(text) {
                Some(words) if plain(&words) == plain(english) || reworded.contains(&text) => {}
                None if crate::shell::on_windows_server() => {
                    println!("Skipped: the words of {text:?}. Windows Server has no {source}.");
                }
                found => wrong.push(format!("{text:?} {source}: {found:?}")),
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
