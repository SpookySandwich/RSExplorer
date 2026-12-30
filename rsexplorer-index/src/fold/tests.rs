use super::*;
use crate::win::sort_key;
use crate::win::testing::{icu, locales};
use std::collections::{BTreeSet, HashSet};
/// One language for each way Windows has to compare texts: most languages share theirs.
fn ways_to_compare() -> Vec<String> {
    let samples: Vec<String> = GROUPS
        .iter()
        .flat_map(|(text, members)| {
            [(*text).to_owned()]
                .into_iter()
                .chain(members.chars().map(String::from))
        })
        .chain(["ch", "lj", "nj", "aa", "ae", "oe", "ue", "xh", "ty", "ll", "ng"].map(String::from))
        .collect();
    let mut seen = HashSet::new();
    locales()
        .into_iter()
        .filter(|locale| {
            let keys: Vec<Key> = samples.iter().map(|text| sort_key(Some(locale), text)).collect();
            seen.insert(keys)
        })
        .collect()
}

#[test]
fn the_table_holds_in_every_language_but_three() {
    let failing: BTreeSet<String> = ways_to_compare()
        .into_iter()
        .filter_map(|locale| {
            let text = first_difference(|text| sort_key(Some(&locale), text))?;
            Some(format!(
                "{locale} {text:?} {:X?}",
                text.chars().map(u32::from).collect::<Vec<_>>()
            ))
        })
        .collect();
    // Albanian takes ý for xh, Hawaiian passes over spaces, and the technical sort of Hungarian has an order of its
    // own for every accent. In these the program asks the index for every name and sorts them out itself
    // (`win::language_is_known`).
    let languages: BTreeSet<&str> = failing.iter().filter_map(|text| text.split(' ').next()).collect();
    assert_eq!(languages, BTreeSet::from(["haw", "hu-HU_technl", "sq"]), "{failing:?}");
}

#[test]
fn chinese_characters_and_syllables_are_alone_in_every_language() {
    let all: Vec<char> = ('\0'..='\u{FFFF}').filter(|&c| alone(c)).collect();
    assert_eq!(all.len(), 6592 + 20992 + 11172);
    for locale in ways_to_compare() {
        let mut keys = HashSet::new();
        for c in &all {
            let key = sort_key(Some(&locale), &c.to_string());
            // No key at all: this Windows is older than the character, which then finds nothing.
            assert!(key.is_none_or(|key| keys.insert(key)), "{locale}: {c}");
        }
        // Nothing that the table knows is taken for one of them.
        for c in ('\0'..'\u{3100}').filter(|&c| folded_char(c, &mut [0; 4]).is_some()) {
            let key = sort_key(Some(&locale), &c.to_string());
            assert!(key.is_none_or(|key| !keys.contains(&key)), "{locale}: {c}");
        }
    }
}

#[test]
fn a_pattern_typed_in_any_case_takes_what_the_program_takes() {
    for c in '\0'..='\u{FFFF}' {
        let Some(name) = name(&c.to_string()) else {
            continue;
        };
        let pattern = pattern(&icu(&c.to_string()));
        // Either the same text, or one with a star for a character that isn't known.
        let start = pattern.split('*').next().unwrap();
        assert!(
            pattern == name || pattern.ends_with('*') && name.starts_with(start),
            "{c}: {pattern} on {name}"
        );
    }
}

#[test]
fn folds_names_as_people_would_expect() {
    assert_eq!(name("Café Menü.TXT").as_deref(), Some("cafe meni.txt"));
    assert_eq!(name("ＦＵＬＬ").as_deref(), Some("fill"));
    assert_eq!(name("Århus"), name("Aarhus"));
    assert_eq!(name("Straße"), name("STRASSE"));
    assert_eq!(name("レポート"), name("れぽーと"));
    assert_eq!(name("2026报告.txt").as_deref(), Some("2026报告.txt"));
    // Not known: a lone accent, an emoji, and what stands in for a broken character.
    for loose in ["cafe\u{301}", "🙂.txt", "a\u{FFFD}b", "a\u{AD}b", "ＷＩＤＥ", "sー"] {
        assert_eq!(name(loose), None, "{loose}");
    }
}

#[test]
fn a_needle_is_what_is_sure_to_be_left_of_a_word() {
    assert_eq!(needle("résumé"), "resime");
    // Inside a name, an a before the word would swallow its e.
    assert_eq!(needle("essen"), "ssen");
    assert_eq!(needle("eee"), "");
    // The longest part between characters that aren't known.
    assert_eq!(needle("ab🙂abc🙂c"), "abc");
    assert_eq!(needle("报告"), "报告");
    assert_eq!(pattern("*.résumé"), "*.resime");
    assert_eq!(pattern("*essen?.txt"), "*ssen*.txt");
    assert_eq!(pattern("essen*"), "essen*");
    assert_eq!(pattern("a🙂b"), "a*b");
}
