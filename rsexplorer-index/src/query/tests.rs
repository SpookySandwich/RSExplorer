use super::*;
use crate::tree::tests::{DAY_500, item_named};
use crate::win::testing::finds;

/// Whether a file called `name` may be what `test` asks for.
fn accepts(test: &Test, name: &str) -> bool {
    item_named(name, |item| {
        Matcher::new(test).unwrap().accepts(&item, &mut String::new())
    })
}

fn like(pattern: &str, name: &str) -> bool {
    accepts(&Test::Like(pattern.into()), name)
}

fn word(word: &str, name: &str) -> bool {
    accepts(&Test::Word(word.into()), name)
}

#[test]
fn globs_match_the_whole_name() {
    assert!(like("*.pdf", "Report.PDF"));
    assert!(!like("*.pdf", "report.pdf.bak"));
    assert!(like("report*", "Report final.docx"));
    assert!(!like("report*", "old report.docx"));
    assert!(like("img_????.jpg", "IMG_0042.JPG"));
    assert!(!like("img_????.jpg", "IMG_42.JPG"));
    assert!(like("*a*b*c*", "xxAyyBzzC"));
    assert!(!like("*a*b*c*", "xxCyyBzzA"));
    assert!(like("*", "anything"));
    // Brackets are literal.
    assert!(like("[1080p]*", "[1080p] Movie.mkv"));
    // Names with other characters: a ? is any number of them there.
    assert!(like("caf?.txt", "café.txt"));
    assert!(like("?on.txt", "æon.txt"));
    assert!(!like("*.pdf", "café.txt"));
    assert!(like("*é.txt", "cafe.txt"), "the program tells them apart");
}

#[test]
fn a_glob_that_only_compares_text_matches_what_the_walk_over_characters_does() {
    let patterns = [
        "report.pdf",
        "*.pdf",
        "*port*",
        "rep*",
        "*r*t*",
        "?eport.pdf",
        "*.???",
        "*",
        "**",
        "***",
        "?",
        "été",
        "*é",
    ];
    let names = [
        "",
        "r",
        "f",
        ".pdf",
        "report.pdf",
        "REPORT.PDF",
        "report.pdf.bak",
        "my report.pdf",
        "Port",
        "ort",
        "é",
        "été.pdf",
        "café",
    ];
    for pattern in patterns {
        let walked = tokens(pattern);
        for name in names {
            assert_eq!(
                Glob::new(pattern).matches(name.as_bytes()),
                glob_walk(&walked, name.as_bytes()),
                "{pattern} on {name}"
            );
        }
    }
}

/// Whether it matches, and how many comparisons the glob matcher made.
fn steps(matched: impl FnOnce() -> bool) -> (bool, usize) {
    STEPS.with(|steps| steps.set(0));
    let answer = matched();
    (answer, STEPS.with(std::cell::Cell::get))
}

#[test]
fn a_pattern_asking_for_more_than_a_name_holds_is_never_walked() {
    // More letters than the longest folded name has: no name can match it.
    let pattern = format!("a*{}", "a".repeat(4 * MAX_NAME + 1));
    assert!(matches!(Glob::for_name(&pattern).0, Pattern::Never));
}

#[test]
fn a_mib_of_stars_is_walked_once() {
    // A MiB of stars between two letters is one token, not a million.
    let pattern = format!("a{}b", "*".repeat(1 << 20));
    assert_eq!(tokens(&pattern), [Token::Lit('a'), Token::Star, Token::Lit('b')]);
}

#[test]
fn a_long_tail_is_matched_once_not_at_every_place() {
    // The last segment is matched at the end of the name, so the one before it is searched only up to there.
    let pattern = format!("*{}*{}b", "a".repeat(100), "a".repeat(100));
    let (matched, steps) = steps(|| like(&pattern, &"a".repeat(255)));
    assert!(!matched);
    assert!(steps < 10_000, "{steps} steps to rule it out");
}

/// Numbers that look random and are the same on each run.
pub(crate) fn random() -> impl FnMut(usize) -> usize {
    let mut seed = 0x1234_5678_9ABC_DEF1u64;
    move |below| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed % below as u64).unwrap()
    }
}

#[test]
fn the_segmented_glob_matches_what_the_walk_does() {
    let mut next = random();
    for _ in 0..20_000 {
        let mut text =
            |alphabet: &[char], most| -> String { (0..next(most)).map(|_| alphabet[next(alphabet.len())]).collect() };
        let tokens = tokens(&text(&['a', 'b', '*', '?', 'é'], 10));
        let name = text(&['a', 'A', 'b', 'é'], 12);
        assert_eq!(
            glob(&tokens, name.as_bytes()),
            glob_walk(&tokens, name.as_bytes()),
            "{tokens:?} on {name}"
        );
    }
}

#[test]
fn words_are_found_as_the_program_finds_them_and_more() {
    for (asked, name) in [
        ("REP", "quarterly_report_v2.txt"),
        ("报告", "2026报告.txt"),
        ("cafe", "café menu.txt"),
        ("café", "cafe plain.txt"),
        ("wide", "ＷＩＤＥ.txt"),
        ("lodz", "łodz.txt"),
        ("aeon", "æon.txt"),
        ("resume", "re\u{301}sume\u{301}.txt"),
        ("aarhus", "Århus.txt"),
        // The program knows better: there port is no word of its own.
        ("port", "airport.txt"),
    ] {
        assert!(word(asked, name), "{asked} in {name}");
    }
    assert!(!word("report", "notes.txt"));
    assert!(!word("report", "报告.txt"));
    assert!(!word("报告", "report.txt"));
    // In plain ASCII a word is only what is written.
    assert!(!word("vino", "vyno.txt"));
    assert!(accepts(&Test::Text("vino".into()), "vyno.txt"));
}

#[test]
fn tests_are_put_together_as_they_say() {
    let anything = Test::anything();
    let nothing = Test::Any(vec![]);
    assert!(accepts(&anything, "a") && !accepts(&nothing, "a"));
    let pictures = Test::Extension(vec!["jpg".into(), "PNG".into()]);
    assert!(accepts(&pictures, "a.JPG") && accepts(&pictures, "é.png"));
    assert!(!accepts(&pictures, "jpg") && !accepts(&pictures, "a.jpg.txt") && !accepts(&pictures, "é.txt"));
    // `item_named` gives a file of 1000 bytes, changed on the 500th day. The index rules out what is clearly other than that.
    for (test, passes) in [
        (Test::File, true),
        (Test::Folder, false),
        (Test::Size(1000, 1000), true),
        (Test::Size(0, 512), false),
        (Test::Size(2000, u64::MAX), false),
        (Test::Modified(DAY_500, DAY_500), true),
        (Test::Modified(DAY_500 + 864_000_000_000, i64::MAX), false),
        (Test::Modified(0, DAY_500 - 864_000_000_000), false),
        (Test::Any(vec![Test::Folder, Test::Word("a".into())]), true),
        (Test::All(vec![Test::File, Test::Word("b".into())]), false),
    ] {
        assert_eq!(accepts(&test, "a.txt"), passes, "{test:?}");
    }
}

#[test]
fn a_test_larger_than_the_program_asks_is_refused() {
    assert!(Matcher::new(&Test::Any(vec![Test::File; MAX_TESTS - 1])).is_some());
    assert!(Matcher::new(&Test::Any(vec![Test::File; MAX_TESTS])).is_none());
    let list = |n: usize| Test::Extension(vec!["a".into(); n]);
    assert!(Matcher::new(&Test::All(vec![list(MAX_EXTENSIONS), list(1)])).is_none());
    let long = "a".repeat(MAX_TEXT + 1);
    for test in [
        Test::Word(long.clone()),
        Test::Text(long.clone()),
        Test::Like(long.clone()),
        Test::Extension(vec![long]),
    ] {
        assert!(Matcher::new(&test).is_none());
    }
}

#[test]
fn ascii_search_finds_every_position() {
    assert!(contains_ascii(b"abcABC", b"abcabc"));
    assert!(contains_ascii(b"xxaBc", b"abc"));
    assert!(!contains_ascii(b"ab", b"abc"));
    assert!(contains_ascii(b"anything", b""));
    assert!(contains_ascii(b"1234", b"34"));
    assert!(contains_ascii(b"aaab", b"aab"));
}

/// The promise behind every "nothing found": what Windows finds in a name, in whatever language, the index never
/// rules out. Names and words are thrown together from characters that Windows has its own ideas about.
#[test]
fn whatever_windows_finds_is_never_ruled_out() {
    let pieces = [
        "a", "e", "o", "u", "i", "y", "v", "w", "s", "t", "h", "c", "z", "x", "A", "E", "ä", "Å", "æ", "ö", "Œ", "ü",
        "ß", "é", "ı", "İ", "ñ", "ł", "đ", "ﬁ", "Ａ", "ｅ", "-", "'", " ", ".", "1", "²", "①", "\u{301}", "\u{AD}",
        "报", "告", "が", "カ", "ー", "お", "オ", "ｶ", "한", "ё", "й", "и", "ς", "Σ", "ά", "🙂",
    ];
    let mut next = random();
    let mut found = 0;
    for language in [
        "en-US",
        "de-DE",
        "de-DE_phoneb",
        "da-DK",
        "nb-NO",
        "sv-SE",
        "fi-FI",
        "et-EE",
        "lt-LT",
        "tr-TR",
        "hu-HU",
        "cs-CZ",
        "hr-HR",
        "es-ES_tradnl",
        "vi-VN",
        "pl-PL",
        "ru-RU",
        "el-GR",
        "ja-JP",
        "ko-KR",
        "zh-CN",
        "zh-TW",
    ] {
        for _ in 0..40_000 {
            let mut text = |most| -> String { (0..=next(most)).map(|_| pieces[next(pieces.len())]).collect() };
            let part = text(3);
            // Half of the names hold the word in some form.
            let name = format!(
                "{}{}{}",
                text(3),
                if text(2).len() > 2 { part.as_str() } else { "" },
                text(3)
            );
            if !finds(language, &name, &part) {
                continue;
            }
            found += 1;
            assert!(
                accepts(&Test::Text(part.clone()), &name),
                "{language}: text {part} in {name}"
            );
            // The program looks for a word in plain ASCII in a name in plain ASCII only as it is written.
            let written =
                !name.is_ascii() || !part.is_ascii() || name.to_ascii_lowercase().contains(&part.to_ascii_lowercase());
            assert!(!written || word(&part, &name), "{language}: word {part} in {name}");
        }
    }
    assert!(found > 100_000, "Windows found {found}");
}
