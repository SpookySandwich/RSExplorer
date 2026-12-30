//! What a search asks of the files it wants.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

/// Something a file or folder must be to be worth a look. The index answers with everything that is, and with some
/// that are not: the program looks at each itself, with Windows' own comparison. A condition that the index can't
/// know, such as one on what is in a file, is left out, or is [`Test::anything`] inside an [`Test::Any`].
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Test {
    /// Every one of these. None asks for nothing.
    All(Vec<Test>),
    /// One of these or more. None finds nothing.
    Any(Vec<Test>),
    /// The name holds this word. Case, accents and width don't count, but a name in plain ASCII holds a word in
    /// plain ASCII only as it is written, which is how Explorer looks for words.
    Word(String),
    /// The name holds this text, as Windows compares texts: in Lithuanian, `y` is `i` in plain ASCII too.
    Text(String),
    /// The whole name is this, with `*` for any characters and `?` for one.
    Like(String),
    /// What is after the last dot of the name is one of these, given in small letters and without the dot.
    Extension(Vec<String>),
    /// It is a file.
    File,
    /// It is a folder.
    Folder,
    /// It is a file of so many bytes, both ends included.
    Size(u64, u64),
    /// It was last changed between these times, both included, in the 100 ns ticks since 1601 of a `FILETIME`.
    Modified(i64, i64),
}

impl Test {
    /// Asks for nothing: every file and folder passes.
    #[must_use]
    pub fn anything() -> Test {
        Test::All(Vec::new())
    }

    /// Asks for what isn't there: nothing passes.
    #[must_use]
    pub fn nothing() -> Test {
        Test::Any(Vec::new())
    }

    /// Every one of `tests`, as simple as it can be said.
    #[must_use]
    pub fn all(tests: Vec<Test>) -> Test {
        if tests.contains(&Test::nothing()) {
            return Test::nothing();
        }
        let mut tests: Vec<Test> = tests.into_iter().filter(|test| *test != Test::anything()).collect();
        // A word can be asked of several properties that are all the name.
        tests.dedup();
        match tests.len() {
            1 => tests.remove(0),
            _ => Test::All(tests),
        }
    }

    /// One of `tests` or more, as simple as it can be said.
    #[must_use]
    pub fn any(tests: Vec<Test>) -> Test {
        if tests.contains(&Test::anything()) {
            return Test::anything();
        }
        let mut tests: Vec<Test> = tests.into_iter().filter(|test| *test != Test::nothing()).collect();
        // A word can be asked of several properties that are all the name.
        tests.dedup();
        match tests.len() {
            1 => tests.remove(0),
            _ => Test::Any(tests),
        }
    }

    /// The pattern of a wildcard search. `*.*` is every name for Explorer, with a dot in it or not.
    #[must_use]
    pub fn like(pattern: &str) -> Test {
        if pattern == "*.*" {
            Test::anything()
        } else {
            Test::Like(pattern.into())
        }
    }

    /// The same without what it asks of names: for a language whose comparison the index doesn't know.
    pub(crate) fn without_names(&self) -> Test {
        let each = |tests: &[Test]| tests.iter().map(Test::without_names).collect();
        match self {
            Test::All(tests) => Test::All(each(tests)),
            Test::Any(tests) => Test::Any(each(tests)),
            Test::Word(_) | Test::Text(_) | Test::Like(_) | Test::Extension(_) => Test::anything(),
            other => other.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tests_are_said_as_simply_as_they_can_be() {
        let (anything, nothing) = (Test::anything, Test::nothing);
        assert_eq!(Test::all(vec![]), anything());
        assert_eq!(Test::all(vec![anything(), Test::File, anything()]), Test::File);
        assert_eq!(Test::all(vec![Test::File, nothing()]), nothing());
        assert_eq!(Test::any(vec![]), nothing());
        assert_eq!(Test::any(vec![nothing(), Test::File]), Test::File);
        assert_eq!(Test::any(vec![Test::File, anything()]), anything());
        assert_eq!(Test::any(vec![Test::File, Test::File]), Test::File);
        let both = vec![Test::File, Test::Folder];
        assert_eq!(Test::all(both.clone()), Test::All(both.clone()));
        assert_eq!(Test::any(both.clone()), Test::Any(both));
    }

    #[test]
    fn a_test_without_names_keeps_the_rest() {
        let test = Test::All(vec![
            Test::Word("a".into()),
            Test::Any(vec![Test::Like("*.b".into()), Test::Folder]),
            Test::Size(1, 2),
        ]);
        let rest = Test::All(vec![
            Test::anything(),
            Test::Any(vec![Test::anything(), Test::Folder]),
            Test::Size(1, 2),
        ]);
        assert_eq!(test.without_names(), rest);
        assert_eq!(Test::like("*.*"), Test::anything());
        assert_eq!(Test::like("*.txt"), Test::Like("*.txt".into()));
    }
}
