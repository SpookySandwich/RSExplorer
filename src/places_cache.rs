//! The navigation pane's places as the last run left them. Reading them on the first frame is
//! what lets the pane open with the list the user last saw, instead of the short list, or the
//! bare This PC tree, that the Shell's own answer fills in a second or more later.
//!
//! The file is small and checks everything it reads: one record the Shell no longer writes
//! costs that row alone, and a file of the wrong version is ignored as if it were missing.

use std::path::PathBuf;

use crate::cache;
use crate::listing::{Location, Section};

const FILE: &str = "places.txt";
const VERSION: &str = "1";
/// Bounds what a malformed file can make the pane build.
const MAX_PLACES: usize = 512;

/// The places the pane last drew, and the show-hidden state they were read under.
pub(crate) struct Stored {
    pub(crate) locations: Vec<Location>,
    pub(crate) show_hidden: bool,
}

pub(crate) fn load() -> Option<Stored> {
    let path = cache::directory()?.join(crate::locale::cache_file(FILE));
    let text = cache::read_text(&path)?;
    decode(&text)
}

fn decode(text: &str) -> Option<Stored> {
    let mut lines = text.lines();
    if lines.next()? != format!("version={VERSION}") {
        return None;
    }
    // The two header lines use key=value. Only location records are
    // tab-separated. A missing visibility setting cannot be assumed false.
    let visibility = lines.next()?;
    let show_hidden = visibility
        .strip_prefix("show_hidden=")
        .or_else(|| visibility.strip_prefix("show_hidden\t"))?
        .parse()
        .ok()?;
    let mut stored = Stored {
        locations: Vec::new(),
        show_hidden,
    };
    for line in lines.take(MAX_PLACES) {
        let mut fields = line.split('\t');
        let Some(kind) = fields.next() else {
            continue;
        };
        let (section, label, path) = match kind {
            "quick" => (
                Section::QuickAccess {
                    pinned: fields.next() == Some("1"),
                },
                fields.next(),
                fields.next(),
            ),
            "lead" => (Section::Lead, fields.next(), fields.next()),
            "tree" => (Section::Tree, fields.next(), fields.next()),
            "drive" => (Section::Drive, fields.next(), fields.next()),
            _ => continue,
        };
        let (Some(label), Some(path)) = (label, path) else {
            continue;
        };
        let (Some(label), Some(path)) = (cache::decode_text(label), cache::decode_os(path)) else {
            continue;
        };
        let path = PathBuf::from(path);
        // A place is a directory or one of the Shell's namespaces; anything else is a record
        // this app no longer understands.
        if !path.is_absolute() && !path.to_string_lossy().starts_with("::") {
            continue;
        }
        stored.locations.push(Location {
            label,
            path,
            section,
        });
    }
    (!stored.locations.is_empty()).then_some(stored)
}

/// Keeps the pane's places for the next window. A place the Shell offered this run is written
/// as it is, so the file stays as small as the list the pane draws.
pub(crate) fn save(locations: &[Location], show_hidden: bool) {
    let Some(directory) = cache::directory() else {
        return;
    };
    let path = directory.join(crate::locale::cache_file(FILE));
    cache::write_text(&path, &encode(locations, show_hidden));
}

fn encode(locations: &[Location], show_hidden: bool) -> String {
    let mut text = format!("version={VERSION}\nshow_hidden={show_hidden}\n");
    for location in locations.iter().take(MAX_PLACES) {
        match location.section {
            Section::Lead => text.push_str("lead"),
            Section::QuickAccess { pinned } => {
                text.push_str("quick\t");
                text.push(if pinned { '1' } else { '0' });
            }
            Section::Tree => text.push_str("tree"),
            Section::Drive => text.push_str("drive"),
        }
        text.push('\t');
        text.push_str(&cache::encode_text(&location.label));
        text.push('\t');
        text.push_str(&cache::encode_os(location.path.as_os_str()));
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_snapshot_preserves_both_visibility_modes() {
        let places = [Location {
            label: "A\tquick link".into(),
            path: PathBuf::from(r"D:\Examples"),
            section: Section::QuickAccess { pinned: true },
        }];
        for show_hidden in [false, true] {
            let snapshot = encode(&places, show_hidden);
            let restored = decode(&snapshot).unwrap();
            assert_eq!(restored.show_hidden, show_hidden);
            assert_eq!(restored.locations.len(), 1);
            let pin = &restored.locations[0];
            assert_eq!(pin.label, places[0].label);
            assert_eq!(pin.section, places[0].section);
            assert_eq!(pin.path, places[0].path);
        }
    }

    #[test]
    fn visibility_is_required_but_bad_location_rows_are_skipped() {
        let rows = "invalid\nlead\t0041\t003a003a0041\n";
        for visibility in ["", "show_hidden=yes\n"] {
            assert!(decode(&format!("version=1\n{visibility}{rows}")).is_none());
        }
        let stored = decode(&format!("version=1\nshow_hidden=true\n{rows}")).unwrap();
        assert!(stored.show_hidden);
        assert_eq!(stored.locations.len(), 1);
        assert_eq!(stored.locations[0].label, "A");
    }
}
