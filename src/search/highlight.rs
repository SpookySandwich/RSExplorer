//! Which letters of a name a search found, for the rows to mark. The same words and the same
//! comparison decide it as decided the search.
use super::words::{self, Breaker, Term};
use std::ops::Range;
#[derive(Default)]
pub(crate) struct Highlights {
    /// Each with whether it has to start a word.
    terms: Vec<(Vec<u16>, bool)>,
    breaker: Option<Breaker>,
}

impl Highlights {
    pub fn new(input: &str) -> Self {
        let Some(breaker) = Breaker::new() else {
            return Self::default();
        };
        let mut terms = Vec::new();
        let mut quoted = false;
        let mut token = String::new();
        let mut skip = false;
        for c in input.chars().chain([' ']) {
            if c == '"' {
                quoted = !quoted;
                token.push(c);
                continue;
            }
            if !quoted && (c.is_whitespace() || matches!(c, '(' | ')')) {
                if token.is_empty() {
                    continue;
                }
                let text = std::mem::take(&mut token);
                if text == "NOT" {
                    skip = true;
                    continue;
                }
                if skip || text.starts_with('-') {
                    skip = false;
                    continue;
                }
                if matches!(text.as_str(), "AND" | "OR") {
                    continue;
                }
                let mut value = text.as_str();
                let mut word = true;
                if let Some((field, v)) = value.split_once(':') {
                    if !matches!(
                        field.to_ascii_lowercase().as_str(),
                        "name"
                            | "filename"
                            | "system.filename"
                            | "system.itemnamedisplay"
                            | "ext"
                            | "extension"
                            | "system.fileextension"
                    ) {
                        continue;
                    }
                    value = v.trim_start_matches(['=', '~']);
                }
                if value.contains(['*', '?', '"']) {
                    word = false;
                }
                for part in value.trim_matches('"').split(['*', '?']) {
                    if word {
                        terms.extend(Term::new(part, &breaker).into_words().map(|w| (w, true)));
                    } else if !part.is_empty() {
                        terms.push((part.encode_utf16().collect(), false));
                    }
                }
            } else {
                token.push(c);
            }
        }
        Self {
            breaker: Some(breaker),
            terms,
        }
    }

    pub fn spans(&self, name: &str) -> Vec<Range<usize>> {
        if self.terms.is_empty() {
            return Vec::new();
        }
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut starts = None;
        let mut found = Vec::new();
        for (term, word) in &self.terms {
            if *word {
                let Some(breaker) = &self.breaker else {
                    continue;
                };
                for place in starts.get_or_insert_with(|| breaker.words(&units)).iter() {
                    if let Some(mut length) = words::length_of(&units[place.start..place.end], term)
                    {
                        // An accent of its own belongs to the letter before it.
                        length += units[place.start + length..]
                            .iter()
                            .take_while(|&&unit| matches!(unit, 0x300..=0x36F | 0x3099 | 0x309A))
                            .count();
                        found.push(place.start..place.start + length);
                    }
                }
            } else {
                let mut from = 0;
                while let Some((at, length)) = words::find(&units[from..], term) {
                    found.push(from + at..from + at + length);
                    from += at + length;
                }
            }
        }
        // From UTF-16 to where the letters are in the name.
        let mut bytes = Vec::with_capacity(units.len() + 1);
        for (offset, c) in name.char_indices() {
            bytes.extend(std::iter::repeat_n(offset, c.len_utf16()));
        }
        bytes.push(name.len());
        let mut spans: Vec<_> = found
            .into_iter()
            .map(|span| bytes[span.start]..bytes[span.end])
            .collect();
        spans.sort_unstable_by_key(|s| s.start);
        let mut result = Vec::<Range<usize>>::new();
        for span in spans {
            // One mark goes on over the space or the dot between two words.
            if let Some(prev) = result.last_mut()
                && (prev.end >= span.start || matches!(&name[prev.end..span.start], " " | "."))
            {
                prev.end = prev.end.max(span.end);
            } else {
                result.push(span);
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expanding_folds_and_word_boundaries_agree_with_the_searcher() {
        let _apartment = crate::shell::Apartment::ole().unwrap();
        for (query, name, expected) in [
            ("strasse", "Straße.txt", "Straße"),
            ("straße", "STRASSE", "STRASSE"),
            ("ss", "ẞ proof", "ẞ"),
            ("οσ", "ος", "ος"),
            ("ffi", "ﬃ.TXT", "ﬃ"),
        ] {
            let found = Highlights::new(query).spans(name);
            assert_eq!(found.len(), 1);
            assert_eq!(&name[found[0].clone()], expected);
        }
        // Non-ASCII characters belong to words in the filename matcher.
        assert!(Highlights::new("note").spans("🌞note").is_empty());
    }
    #[test]
    fn highlight_matches_only_visible_terms_and_preserves_utf8_boundaries() {
        let _apartment = crate::shell::Apartment::ole().unwrap();
        for (query, file, expected) in [
            ("a", "Alpha folder", 0..1),
            ("name:*.txt OR kind:music", "A.TXT", 1..5),
            ("a NOT folder", "Alpha folder", 0..1),
            ("report fi", "report final.txt", 0..9),
            ("txt report", "report.txt", 0..10),
        ] {
            assert_eq!(
                Highlights::new(query).spans(file),
                std::slice::from_ref(&expected),
                "{query} on {file}"
            );
        }
        assert_eq!(
            Highlights::new("copy 1").spans("copy (1).txt"),
            [0..4, 6..7]
        );
        assert_eq!(
            Highlights::new("under score").spans("under_score.txt"),
            [0..5, 6..11]
        );
        let name = "İstanbul E\u{301}té 🌞";
        let found = Highlights::new("istanbul e 🌞").spans(name);
        assert_eq!(
            found
                .iter()
                .map(|span| &name[span.clone()])
                .collect::<Vec<_>>(),
            ["İstanbul E\u{301}", "🌞"]
        );
        let ranges = Highlights::new("i").spans(name);
        assert_eq!(&name[ranges[0].clone()], "İ");
    }
}
