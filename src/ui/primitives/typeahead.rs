//! Shared incremental search for lists, trees and grids.
use std::time::{Duration, Instant};

pub(crate) const TYPING_PAUSE: Duration = Duration::from_secs(1);

/// A repeated character steps to the next matching item. Retain the typed
/// characters in case they are the beginning of a longer name.
pub(crate) fn type_prefix(
    state: &mut Option<(String, Instant)>,
    letter: char,
    now: Instant,
) -> (String, bool) {
    let mut typed = state
        .take()
        .filter(|(_, last)| now.duration_since(*last) < TYPING_PAUSE)
        .map(|(text, _)| text)
        .unwrap_or_default();
    typed.extend(letter.to_lowercase());
    let mut letters = typed.chars();
    let first = letters.next().unwrap_or(letter);
    let stepping = letters.all(|next| next == first);
    let prefix = if stepping {
        first.to_string()
    } else {
        typed.clone()
    };
    *state = Some((typed, now));
    (prefix, stepping)
}

pub(crate) fn matches_name(name: &str, prefix: &str) -> bool {
    let mut name = name.chars().flat_map(char::to_lowercase);
    prefix.chars().all(|ch| name.next() == Some(ch))
}
