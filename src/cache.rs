//! Caches kept on disk beside the preferences, so a window opens with what the last run saw:
//! the navigation pane's places, the drives' labels, the Shell's type names, and the icons it
//! draws at the larger sizes. Icon pixels are both read and written off the UI thread.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{Read as _, Write as _};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// The largest file a cache may become. A bigger one is treated as malformed and rewritten.
const MAX_BYTES: usize = 4 * 1024 * 1024;
/// Keeps a corrupt or runaway entry from being decoded into a huge allocation.
const MAX_UNITS: usize = 32_768;
/// Bounds a table of records, such as one row per file extension.
const MAX_RECORDS: usize = 4096;

/// The folder of everything the app keeps for the user. Each run of the unit tests has a new one
/// beside the test program, and neither reads nor writes the user's settings and caches.
pub(crate) fn profile() -> Option<PathBuf> {
    #[cfg(not(test))]
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    #[cfg(test)]
    let root = {
        static RUN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        let run = RUN.get_or_init(|| format!("profile-{}", unique_suffix()));
        std::env::current_exe().ok()?.parent()?.join(run)
    };
    root.is_absolute().then(|| root.join("RSExplorer"))
}

/// The folder the caches live in, beside the preferences file that names the app's settings.
pub(crate) fn directory() -> Option<PathBuf> {
    Some(profile()?.join("cache"))
}

pub(crate) fn read(path: &Path) -> Option<Vec<u8>> {
    let mut file = fs::File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    if length > MAX_BYTES as u64 {
        return None;
    }
    // Cache files are atomically replaced, never appended to. Reserve exactly
    // the known allocation so a read checking EOF can't double a pixel buffer.
    let mut data = vec![0; length as usize];
    file.read_exact(&mut data).ok()?;
    (file.read(&mut [0]).ok()? == 0).then_some(data)
}

pub(crate) fn read_text(path: &Path) -> Option<String> {
    read(path).map(|data| String::from_utf8_lossy(&data).into_owned())
}

/// Replaces a cache file in one step, so a reader never sees half a write. A cache that cannot
/// be written costs only the next run's head start. Close the temporary
/// file before renaming, but don't force a storage-device flush for each
/// reproducible icon. Preferences use a separate durable writer.
pub(crate) fn replace(path: &Path, contents: &[u8]) {
    if contents.len() <= MAX_BYTES {
        replace_with_footer(path, contents, &[]);
    }
}

/// A picture's filename already includes its revision. Most writes create
/// a new cache entry. Exclusive creation hides incomplete pixels from
/// other readers and avoids a second filesystem transaction per preview.
/// Never follow, truncate or write through an existing link.
pub(crate) fn write_raster(path: &Path, pixels: &[u8], footer: &[u8]) {
    use std::{io::ErrorKind, os::windows::fs::OpenOptionsExt};

    if pixels.len().saturating_add(footer.len()) > MAX_BYTES {
        return;
    }
    match OpenOptions::new()
        .create_new(true)
        .write(true)
        .share_mode(0)
        .open(path)
    {
        Ok(mut file) => {
            if file
                .write_all(pixels)
                .and_then(|()| file.write_all(footer))
                .is_err()
            {
                // Incomplete files have no valid dimensions and are ignored.
                let _ = file.set_len(0);
            }
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            replace_with_footer(path, pixels, footer);
        }
        Err(_) => {}
    }
}

fn replace_with_footer(path: &Path, contents: &[u8], footer: &[u8]) {
    let temporary = path.with_extension(format!("{}.tmp", unique_suffix()));
    let Ok(mut file) = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
    else {
        return;
    };
    let written = file
        .write_all(contents)
        .and_then(|()| file.write_all(footer));
    drop(file);
    if written.is_err() || fs::rename(&temporary, path).is_err() {
        let _ = fs::remove_file(&temporary);
    }
}

pub(crate) fn write_text(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    replace(path, text.as_bytes());
}

/// Any text as hex digits of its UTF-16 units, so a label holding a tab, a line break or a
/// surrogate character survives being written one record to a line.
pub(crate) fn encode_os(value: &OsStr) -> String {
    let mut encoded = String::with_capacity(value.encode_wide().count() * 4);
    for unit in value.encode_wide() {
        encoded.push_str(&format!("{unit:04x}"));
    }
    encoded
}

pub(crate) fn decode_os(value: &str) -> Option<OsString> {
    if value.len() > MAX_UNITS * 4 || !value.len().is_multiple_of(4) {
        return None;
    }
    let mut units = Vec::with_capacity(value.len() / 4);
    for start in (0..value.len()).step_by(4) {
        units.push(u16::from_str_radix(value.get(start..start + 4)?, 16).ok()?);
    }
    if units.contains(&0) {
        return None;
    }
    Some(OsString::from_wide(&units))
}

pub(crate) fn encode_text(value: &str) -> String {
    encode_os(OsStr::new(value))
}

pub(crate) fn decode_text(value: &str) -> Option<String> {
    decode_os(value).map(|text| text.to_string_lossy().into_owned())
}

/// One cache file of text values by a short key, such as a drive letter or a file extension.
/// A record whose key or value will not decode is dropped, so a stale or malformed file costs
/// only the entries it got wrong.
#[derive(Default)]
pub(crate) struct Records {
    entries: BTreeMap<String, String>,
}

impl Records {
    pub(crate) fn load(name: &str) -> Self {
        let Some(path) =
            directory().map(|directory| directory.join(crate::locale::cache_file(name)))
        else {
            return Self::default();
        };
        let mut records = Self::default();
        let Some(text) = read_text(&path) else {
            return records;
        };
        for line in text.lines().take(MAX_RECORDS) {
            let Some((key, value)) = line.split_once('\t') else {
                continue;
            };
            if key.is_empty() {
                continue;
            }
            if let Some(value) = decode_text(value) {
                records.entries.insert(key.to_owned(), value);
            }
        }
        records
    }

    pub(crate) fn get(&self, key: &str) -> Option<&String> {
        self.entries.get(key)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        self.entries.iter()
    }

    pub(crate) fn insert(&mut self, key: String, value: String) -> bool {
        if self.entries.len() >= MAX_RECORDS && !self.entries.contains_key(&key) {
            return false;
        }
        self.entries.insert(key, value.clone()).as_ref() != Some(&value)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(crate) fn save(&self, name: &str) {
        let Some(path) =
            directory().map(|directory| directory.join(crate::locale::cache_file(name)))
        else {
            return;
        };
        let mut text = String::new();
        for (key, value) in &self.entries {
            text.push_str(key);
            text.push('\t');
            text.push_str(&encode_text(value));
            text.push('\n');
        }
        write_text(&path, &text);
    }
}

fn unique_suffix() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("{}-{}-{sequence}", std::process::id(), now.as_nanos())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_tests_keep_out_of_the_users_profile() {
        let own = profile().unwrap();
        assert!(own.starts_with(std::env::current_exe().unwrap().parent().unwrap()));
        let users =
            std::env::var_os("LOCALAPPDATA").map(|path| Path::new(&path).join("RSExplorer"));
        assert_ne!(Some(&own), users.as_ref());
        assert_eq!(profile().as_ref(), Some(&own), "one folder for a whole run");
        assert_eq!(directory().unwrap(), own.join("cache"));
    }

    #[test]
    fn a_raster_replacement_does_not_write_through_an_existing_link() {
        let dir = std::env::temp_dir().join(format!("rsexplorer-cache-{}", unique_suffix()));
        fs::create_dir(&dir).unwrap();
        let first = dir.join("first.img");
        let second = dir.join("second.img");
        write_raster(&first, b"pixels", b"footer");
        assert_eq!(read(&first).unwrap(), b"pixelsfooter");
        fs::hard_link(&first, &second).unwrap();
        write_raster(&second, b"new", b"dims");
        assert_eq!(read(&first).unwrap(), b"pixelsfooter");
        assert_eq!(read(&second).unwrap(), b"newdims");
        fs::remove_file(&first).unwrap();
        fs::remove_file(&second).unwrap();
        fs::remove_dir(&dir).unwrap();
    }
}
