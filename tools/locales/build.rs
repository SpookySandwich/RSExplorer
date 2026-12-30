//! Turns `locales/*.toml` into the `Text` enum and one table per language.
//! A translation that is missing, unknown, or drops a placeholder stops the build.

use std::{collections::BTreeMap, fmt::Write as _, fs, path::Path};

/// The languages RSExplorer's own messages are translated into, and their tables' names.
const LANGUAGES: [(&str, &str); 4] = [
    ("zh-CN", "SIMPLIFIED_CHINESE"),
    ("zh-TW", "TRADITIONAL_CHINESE"),
    ("ja", "JAPANESE"),
    ("ko", "KOREAN"),
];

pub fn generate(out: &Path) {
    println!("cargo:rerun-if-changed=locales");
    println!("cargo:rerun-if-changed=tools/locales/build.rs");
    let english = read("en");
    let windows: BTreeMap<_, _> = read("windows").into_iter().collect();
    for key in windows.keys() {
        assert!(
            english.iter().any(|(k, _)| k == key),
            "locales/windows.toml: unknown key {key}"
        );
    }

    let mut code = String::from(
        "/// Every string RSExplorer shows. The words are in `locales`.\n\
         #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]\n\
         #[allow(clippy::enum_variant_names)]\n\
         #[repr(u16)]\npub(crate) enum Text {\n",
    );
    for (key, text) in &english {
        writeln!(code, "    /// {}\n    {key},", text.escape_debug()).unwrap();
    }
    writeln!(
        code,
        "}}\npub(crate) const COUNT: usize = {};",
        english.len()
    )
    .unwrap();
    #[allow(clippy::write_literal)]
    writeln!(
        code,
        "#[cfg(test)]\npub(crate) static ALL: [Text; COUNT] = [{}];",
        english
            .iter()
            .map(|(key, _)| format!("Text::{key}"))
            .collect::<Vec<_>>()
            .join(", ")
    )
    .unwrap();
    table(
        &mut code,
        "ENGLISH",
        english.iter().map(|(_, text)| text.as_str()),
    );
    table(
        &mut code,
        "WINDOWS",
        english
            .iter()
            .map(|(key, _)| windows.get(key).map_or("", String::as_str)),
    );
    for (file, name) in LANGUAGES {
        let words: BTreeMap<_, _> = read(file).into_iter().collect();
        for (key, text) in &words {
            let Some((_, source)) = english.iter().find(|(k, _)| k == key) else {
                panic!("locales/{file}.toml: unknown key {key}");
            };
            assert_eq!(
                placeholders(source),
                placeholders(text),
                "locales/{file}.toml: {key} has different placeholders"
            );
        }
        for (key, _) in &english {
            assert!(
                words.contains_key(key) || windows.contains_key(key),
                "locales/{file}.toml: {key} is not translated"
            );
        }
        table(
            &mut code,
            name,
            english
                .iter()
                .map(|(key, _)| words.get(key).map_or("", String::as_str)),
        );
    }
    fs::write(out.join("locale.rs"), code).expect("write the string tables");
}

fn table<'a>(code: &mut String, name: &str, rows: impl Iterator<Item = &'a str>) {
    writeln!(code, "pub(crate) static {name}: [&str; COUNT] = [").unwrap();
    for text in rows {
        writeln!(code, "    {text:?},").unwrap();
    }
    code.push_str("];\n");
}

/// The files hold `Key = "text"` lines and comments, a subset of TOML.
fn read(name: &str) -> Vec<(String, String)> {
    let path = format!("locales/{name}.toml");
    let text = fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
    let mut rows: Vec<(String, String)> = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let row = line.split_once('=').and_then(|(key, value)| {
            let value = value.trim().strip_prefix('"')?.strip_suffix('"')?;
            Some((key.trim().to_owned(), unescape(value)?))
        });
        let Some((key, value)) = row else {
            panic!("{path}:{}: expected Key = \"text\"", index + 1);
        };
        assert!(
            !value.trim().is_empty() && rows.iter().all(|(k, _)| *k != key),
            "{path}:{}: {key} is empty or repeated",
            index + 1
        );
        rows.push((key, value));
    }
    rows
}

fn unescape(text: &str) -> Option<String> {
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        result.push(match c {
            '\\' => match chars.next()? {
                'n' => '\n',
                't' => '\t',
                c @ ('"' | '\\') => c,
                _ => return None,
            },
            '"' => return None,
            c => c,
        });
    }
    Some(result)
}

/// Which of {0}, {1}… a string uses. A language may repeat or reorder them.
fn placeholders(text: &str) -> Vec<char> {
    let mut found: Vec<char> = text
        .split('{')
        .skip(1)
        .filter_map(|rest| rest.chars().next())
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}
