//! Windows' multivalued System.Kind classification. Read once per process on the
//! first search worker that needs it. No per-file property store or hydration.
//! https://learn.microsoft.com/windows/win32/properties/props-system-kind
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    sync::{LazyLock, Mutex, OnceLock},
};
use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Kind {
    Folder,
    Document,
    Picture,
    Music,
    Video,
    Program,
    Other,
    Calendar,
    Communication,
    Contact,
    Email,
    Feed,
    Game,
    InstantMessage,
    Journal,
    Link,
    Movie,
    Note,
    Playlist,
    RecordedTv,
    SearchFolder,
    Task,
    WebHistory,
}

const NAMES: &[(&str, Kind)] = &[
    ("folder", Kind::Folder),
    ("document", Kind::Document),
    ("picture", Kind::Picture),
    ("music", Kind::Music),
    ("video", Kind::Video),
    ("program", Kind::Program),
    ("other", Kind::Other),
    ("calendar", Kind::Calendar),
    ("communication", Kind::Communication),
    ("contact", Kind::Contact),
    ("email", Kind::Email),
    ("feed", Kind::Feed),
    ("game", Kind::Game),
    ("instantmessage", Kind::InstantMessage),
    ("journal", Kind::Journal),
    ("link", Kind::Link),
    ("movie", Kind::Movie),
    ("note", Kind::Note),
    ("playlist", Kind::Playlist),
    ("recordedtv", Kind::RecordedTv),
    ("searchfolder", Kind::SearchFolder),
    ("task", Kind::Task),
    ("webhistory", Kind::WebHistory),
];

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Kinds(u32);

impl Kind {
    pub(crate) fn mask(self) -> Kinds {
        Kinds(1 << self as u8)
    }
}

impl Kinds {
    pub(crate) fn matching(mut predicate: impl FnMut(&str) -> bool) -> Self {
        let mut set = Self::default();
        for &(name, kind) in NAMES {
            if predicate(name) {
                set.0 |= kind.mask().0;
            }
        }
        set
    }
    pub(crate) fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    pub(crate) fn for_name(name: &[u16], directory: bool) -> Self {
        if directory {
            return Kind::Folder.mask();
        }
        let Some(dot) = name
            .iter()
            .rposition(|&v| v == b'.' as u16)
            .filter(|&pos| pos > 0)
        else {
            return Kind::Other.mask();
        };
        Self::for_extension(&name[dot + 1..])
    }
    pub(crate) fn for_extension(extension: &[u16]) -> Self {
        map()
            .get(extension)
            .copied()
            .unwrap_or_else(|| Kind::Other.mask())
    }

    /// The extensions of the files of these kinds. `None` if files of all other types are among them.
    pub(crate) fn extensions(self) -> Option<Vec<String>> {
        if self.intersects(Kind::Other.mask()) {
            return None;
        }
        let of_these = map().iter().filter(|(_, kinds)| self.intersects(**kinds));
        Some(
            of_these
                .map(|(extension, _)| String::from_utf16_lossy(extension))
                .collect(),
        )
    }
}

fn map() -> &'static HashMap<Vec<u16>, Kinds> {
    static MAP: OnceLock<HashMap<Vec<u16>, Kinds>> = OnceLock::new();
    MAP.get_or_init(load)
}

fn load() -> HashMap<Vec<u16>, Kinds> {
    let mut map = HashMap::new();
    let mut insert = |extension: &str, kind: Kinds| {
        let ext = extension.trim_start_matches('.');
        if ext.is_empty() || kind.0 == 0 {
            return;
        }
        map.entry(
            ext.to_ascii_lowercase()
                .encode_utf16()
                .collect::<Vec<u16>>(),
        )
        .or_insert(Kinds::default())
        .0 |= kind.0;
    };
    if let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Explorer\KindMap")
    {
        use winreg::types::FromRegValue;
        for (name, value) in key.enum_values().flatten() {
            let Ok(text) = String::from_reg_value(&value) else {
                continue;
            };
            insert(
                &name,
                Kinds::matching(|kind| {
                    text.split(';').any(|s| kind.eq_ignore_ascii_case(s.trim()))
                }),
            );
        }
    }
    // An archive is a folder too, and so are a library and a saved search.
    let archives = super::commands::archive_types();
    for extension in archives
        .iter()
        .map(String::as_str)
        .chain(["library-ms", "search-ms"])
    {
        insert(extension, Kind::Folder.mask());
    }
    map
}

/// The type of folder that a file of this type speaks for. Windows takes far fewer types for
/// documents here than its search does: neither a PDF nor a text file.
pub(crate) fn perceived(extension: &OsStr) -> Option<&'static str> {
    use windows::{
        Win32::UI::Shell::{
            AssocGetPerceivedType,
            Common::{
                PERCEIVED, PERCEIVED_TYPE_AUDIO, PERCEIVED_TYPE_DOCUMENT, PERCEIVED_TYPE_IMAGE,
                PERCEIVED_TYPE_VIDEO,
            },
        },
        core::HSTRING,
    };
    static KNOWN: LazyLock<Mutex<HashMap<OsString, Option<&'static str>>>> =
        LazyLock::new(Default::default);
    if extension.is_empty() {
        return None;
    }
    let mut known = KNOWN.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(&found) = known.get(extension) {
        return found;
    }
    let mut dotted = OsString::from(".");
    dotted.push(extension);
    let (mut kind, mut flags) = (PERCEIVED::default(), 0);
    let asked = unsafe {
        AssocGetPerceivedType(
            &HSTRING::from(dotted.as_os_str()),
            &mut kind,
            &mut flags,
            None,
        )
    };
    let found = asked.ok().and(match kind {
        PERCEIVED_TYPE_IMAGE => Some("Pictures"),
        PERCEIVED_TYPE_AUDIO => Some("Music"),
        PERCEIVED_TYPE_VIDEO => Some("Videos"),
        PERCEIVED_TYPE_DOCUMENT => Some("Documents"),
        _ => None,
    });
    known.insert(extension.to_owned(), found);
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn few_types_make_a_folder_of_documents() {
        for (extension, folder) in [
            ("jpg", Some("Pictures")),
            ("MP3", Some("Music")),
            ("mp4", Some("Videos")),
            ("html", Some("Documents")),
            ("txt", None),
            ("", None),
        ] {
            assert_eq!(perceived(OsStr::new(extension)), folder, "{extension}");
        }
    }

    #[test]
    fn folders_and_multi_kind_files() {
        let kinds =
            |name: &str, dir: bool| Kinds::for_name(&name.encode_utf16().collect::<Vec<_>>(), dir);
        assert_eq!(kinds("album.jpg", true), Kind::Folder.mask());
        assert_eq!(kinds(".pdf", false), Kind::Other.mask());
        assert!(kinds("report.docx", false).intersects(Kind::Document.mask()));
        // Windows opens an archive as a folder, and does not count this one as a document.
        assert!(kinds("file.zip", false).intersects(Kind::Folder.mask()));
        assert_eq!(kinds("notes.md", false), Kind::Other.mask());
        let documents = Kind::Document.mask().extensions().unwrap();
        assert!(documents.iter().any(|extension| extension == "docx"));
        assert!(!documents.iter().any(|extension| extension == "jpg"));
        assert_eq!(
            Kinds(Kind::Document.mask().0 | Kind::Other.mask().0).extensions(),
            None
        );
    }
}
