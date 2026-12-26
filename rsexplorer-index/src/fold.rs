//! The form names and words are compared in.
//!
//! The program decides what matches, with Windows' own comparison: it takes `café` for `cafe`, `ＷＩＤＥ` for
//! `wide` and, in Danish, `Århus` for `aarhus`. The index only rules out what cannot match. So whatever Windows may
//! take as the same must fold to the same text here, in every language. Folding more together than that is harmless:
//! the program sorts it out. A name with a character that is not known here is `loose`: nothing rules it out by its
//! name.
//!
//! The groups below were read from Windows itself, and `holds` compares them with it again: for every language in
//! the tests, and for the user's own language before the program relies on them.

#![forbid(unsafe_code)]

use std::sync::LazyLock;

/// Each group's text, and the characters that fold to it besides that text itself. Capitals are added when the
/// table is made.
const GROUPS: &[(&str, &str)] = &[
    ("a", "ªàáâãäåæāăąǎạảấầẩẫậắằẳẵặ"),
    ("c", "çćĉċč"),
    ("d", "ðďđ"),
    ("e", "èéêëēĕėęěẹẻẽếềểễệ"),
    ("g", "ĝğġģ"),
    ("h", "ĥħ"),
    // Lithuanian takes y for i, and Danish and Finnish take ü for y.
    ("i", "yuìíîïĩīĭįıùúûüũūŭůűųưýÿŷǐǔǖǘǚǜỉịụủứừửữựỳỵỷỹ"),
    ("ij", "ĳ"),
    ("j", "ĵ"),
    ("k", "ķ"),
    ("l", "ĺļľŀł"),
    ("n", "ñńņň"),
    ("o", "ºòóôõöøœōŏőơǒọỏốồổỗộớờởỡợ"),
    ("r", "ŕŗř"),
    ("s", "śŝşšș"),
    ("ss", "ßẞ"),
    ("t", "ţťț"),
    ("th", "þ"),
    // Estonian takes w for v.
    ("v", "w"),
    ("z", "źżž"),
    ("1", "¹"),
    ("2", "²"),
    ("3", "³"),
    ("α", "ά"),
    ("β", ""),
    ("γ", ""),
    ("δ", ""),
    ("ε", "έ"),
    ("ζ", ""),
    ("η", "ή"),
    ("θ", ""),
    ("ι", "ίϊΐ"),
    ("κ", ""),
    ("λ", ""),
    ("μ", "µ"),
    ("ν", ""),
    ("ξ", ""),
    ("ο", "ό"),
    ("π", ""),
    ("ρ", ""),
    ("σ", "ς"),
    ("τ", ""),
    ("υ", "ύϋΰ"),
    ("φ", ""),
    ("χ", ""),
    ("ψ", ""),
    ("ω", "ώ"),
    ("а", ""),
    ("б", ""),
    ("в", ""),
    ("г", "ѓ"),
    ("д", ""),
    ("е", "ёѐ"),
    ("ж", ""),
    ("з", ""),
    ("и", "йѝ"),
    ("к", "ќ"),
    ("л", ""),
    ("м", ""),
    ("н", ""),
    ("о", ""),
    ("п", ""),
    ("р", ""),
    ("с", ""),
    ("т", ""),
    ("у", "ў"),
    ("ф", ""),
    ("х", ""),
    ("ц", ""),
    ("ч", ""),
    ("ш", ""),
    ("щ", ""),
    ("ъ", ""),
    ("ы", ""),
    ("ь", ""),
    ("э", ""),
    ("ю", ""),
    ("я", ""),
    ("є", ""),
    ("і", "ї"),
    ("ј", ""),
    ("љ", ""),
    ("њ", ""),
    ("ћ", ""),
    ("џ", ""),
    ("あ", "ぁァア"),
    ("い", "ぃィイ"),
    ("う", "ぅゔゥウヴ"),
    ("え", "ぇェエ"),
    ("お", "ぉォオ"),
    ("か", "がゕカガヵ"),
    ("き", "ぎキギ"),
    ("く", "ぐクグ"),
    ("け", "げゖケゲヶ"),
    ("こ", "ごコゴ"),
    ("さ", "ざサザ"),
    ("し", "じシジ"),
    ("す", "ずスズ"),
    ("せ", "ぜセゼ"),
    ("そ", "ぞソゾ"),
    ("た", "だタダ"),
    ("ち", "ぢチヂ"),
    ("つ", "っづッツヅ"),
    ("て", "でテデ"),
    ("と", "どトド"),
    ("な", "ナ"),
    ("に", "ニ"),
    ("ぬ", "ヌ"),
    ("ね", "ネ"),
    ("の", "ノ"),
    ("は", "ばぱハバパ"),
    ("ひ", "びぴヒビピ"),
    ("ふ", "ぶぷフブプ"),
    ("へ", "べぺヘベペ"),
    ("ほ", "ぼぽホボポ"),
    ("ま", "マ"),
    ("み", "ミ"),
    ("む", "ム"),
    ("め", "メ"),
    ("も", "モ"),
    ("や", "ゃャヤ"),
    ("ゆ", "ゅュユ"),
    ("よ", "ょョヨ"),
    ("ら", "ラ"),
    ("り", "リ"),
    ("る", "ル"),
    ("れ", "レ"),
    ("ろ", "ロ"),
    ("わ", "ゎヮワヷ"),
    ("ゐ", "ヰヸ"),
    ("ゑ", "ヱヹ"),
    ("を", "ヲヺ"),
    ("ん", "ン"),
    ("ー", ""),
];

/// Signs that Windows takes for nothing else.
const SIGNS: &str = "\u{A0}¡§¨©«¬®¯°±´¶·¸»¼½¾¿×÷‘’‚“”„†‡•…‹›€、。〈〉《》「」『』【】〔〕〖〗・★☆♀♂♠♡♢♣♥♦♪♫♭♯";

/// Where the table ends: past the kana.
const END: usize = 0x3100;

/// For each character below `END`: 0 when it is not known, 1 when it stands for itself, else its group plus 2.
static TABLE: LazyLock<Box<[u8]>> = LazyLock::new(|| {
    let mut table = vec![0u8; END].into_boxed_slice();
    let mut put = |c: char, entry: u8| {
        if let Some(slot) = table.get_mut(c as usize) {
            *slot = entry;
        }
    };
    (0x20..0x7F_u8).for_each(|b| put(char::from(b), 1));
    SIGNS.chars().for_each(|c| put(c, 1));
    for (i, (text, members)) in GROUPS.iter().enumerate() {
        let entry = u8::try_from(i + 2).unwrap_or(0);
        let own = text.chars().filter(|_| text.chars().count() == 1);
        for c in own.chain(members.chars()) {
            put(c, entry);
            let mut capital = c.to_uppercase();
            if let (Some(capital), None) = (capital.next(), capital.next()) {
                put(capital, entry);
            }
        }
    }
    table
});

/// Chinese characters and Hangul syllables, which Windows takes for nothing else.
fn alone(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7A3}')
}

/// What `c` folds to by itself, written with `buffer`; `None` when it is not known.
fn folded_char(c: char, buffer: &mut [u8; 4]) -> Option<&str> {
    // The wide forms of ASCII. Windows passes over the wide hyphen and apostrophe, so they are not known.
    let c = match c {
        '\u{3000}' => ' ',
        '\u{FF07}' | '\u{FF0D}' => return None,
        // In Estonian, which has an order of its own for the letters around V, these are Õ and its neighbours.
        'Ｖ' | 'Ｗ' | 'ｖ' | 'ｗ' => return None,
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0)?,
        c => c,
    };
    if alone(c) {
        return Some(c.encode_utf8(buffer));
    }
    match TABLE.get(c as usize).copied()? {
        0 => None,
        1 => Some(c.to_ascii_lowercase().encode_utf8(buffer)),
        entry => GROUPS.get(usize::from(entry) - 2).map(|group| group.0),
    }
}

fn kana(c: char) -> bool {
    matches!(c, 'あ'..='ん')
}

/// A kana that can lengthen the one before it. Windows can take the long sound mark for the vowel it repeats.
fn vowel(c: char) -> bool {
    matches!(c, 'あ' | 'い' | 'う' | 'え' | 'お')
}

/// Whether `c` says nothing after `before`: ä can be ae, å can be aa, and a long kana can be written in two ways.
fn passed_over(c: char, before: Option<char>) -> bool {
    match c {
        'e' => matches!(before, Some('a' | 'o' | 'i')),
        'a' => before == Some('a'),
        c => (vowel(c) || c == 'ー') && before.is_some_and(kana),
    }
}

/// Appends a folded text to `out` a character at a time.
#[derive(Default)]
struct Folder {
    out: String,
    before: Option<char>,
}

impl Folder {
    /// False when `c` is not known. Nothing is appended then.
    fn push(&mut self, c: char) -> bool {
        // After anything but kana, Windows takes the mark for one more of the character before it.
        if c == 'ー' && !self.before.is_some_and(kana) {
            return false;
        }
        let mut buffer = [0; 4];
        let Some(text) = folded_char(c, &mut buffer) else {
            return false;
        };
        for c in text.chars() {
            if !passed_over(c, self.before) {
                self.out.push(c);
                self.before = Some(c);
            }
        }
        true
    }
}

/// The folded form of a name, or `None` for a loose one.
pub(crate) fn name(text: &str) -> Option<String> {
    let mut folder = Folder {
        out: String::with_capacity(text.len()),
        before: None,
    };
    text.chars().all(|c| folder.push(c)).then_some(folder.out)
}

/// Folds an ASCII name into `out`, which is emptied first.
#[cfg(feature = "service")]
pub(crate) fn ascii_into(name: &[u8], out: &mut String) {
    let mut folder = Folder {
        out: std::mem::take(out),
        before: None,
    };
    folder.out.clear();
    for &b in name {
        // A control character can't be in a name that Windows accepts, and matches nothing.
        let _ = folder.push(char::from(b));
    }
    *out = folder.out;
}

/// What a folded text can lose at its front: inside a name, what comes before it can swallow these.
#[cfg(feature = "service")]
fn without_front(text: &str) -> &str {
    text.trim_start_matches(|c| c == 'e' || vowel(c))
}

/// The longest part of a word that every matching name's folded form must hold. It can be empty.
#[cfg(feature = "service")]
pub(crate) fn needle(word: &str) -> String {
    let mut best = String::new();
    let mut folder = Folder::default();
    for c in word.chars().map(Some).chain([None]) {
        if c.is_some_and(|c| folder.push(c)) {
            continue;
        }
        let part = without_front(&folder.out);
        if part.len() > best.len() {
            best = part.to_owned();
        }
        folder = Folder::default();
    }
    best
}

/// A pattern of `*` and `?` for folded names. It takes more than the pattern itself does: folding changes how many
/// characters a name has, so a `?` stands for any number of them.
#[cfg(feature = "service")]
pub(crate) fn pattern(pattern: &str) -> String {
    let mut out = String::new();
    let mut folder = Folder::default();
    let mut after_star = false;
    for c in pattern.chars().map(Some).chain([None]) {
        if c.is_some_and(|c| !matches!(c, '*' | '?') && folder.push(c)) {
            continue;
        }
        let text = std::mem::take(&mut folder).out;
        out.push_str(if after_star { without_front(&text) } else { &text });
        if c.is_some() {
            out.push('*');
            after_star = true;
        }
    }
    out
}

/// How a comparison of Windows sees a text: `None` when it passes over it.
pub(crate) type Key = Option<Vec<u8>>;

/// Whether everything that `key` takes as the same folds to the same text. `key` is Windows' comparison in one
/// language.
pub(crate) fn holds(key: impl Fn(&str) -> Key) -> bool {
    first_difference(key).is_none()
}

/// The first text that `key` sees otherwise than the table does.
fn first_difference(key: impl Fn(&str) -> Key) -> Option<String> {
    let singles = ('\0'..'\u{3100}').chain('\u{FF01}'..='\u{FF5E}');
    let pairs = (b'a'..=b'z').flat_map(|a| (b'a'..=b'z').map(move |b| [a, b]));
    let texts = singles
        .map(String::from)
        .filter(|text| name(text).is_some())
        .chain(pairs.map(|pair| pair.map(char::from).iter().collect()));
    let mut seen = std::collections::HashMap::new();
    for text in texts {
        // Windows weighs these two apart from all others, and takes them for nothing else.
        if text == "-" || text == "'" {
            continue;
        }
        let (Some(key), Some(folded)) = (key(&text), name(&text)) else {
            return Some(text);
        };
        if *seen.entry(key).or_insert_with(|| folded.clone()) != folded {
            return Some(text);
        }
    }
    None
}

#[cfg(test)]
#[cfg(feature = "service")]
mod tests;
