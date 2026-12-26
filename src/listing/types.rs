//! The types of files that have been listed: what Windows calls each and what it shows of the
//! extension. They change only with the registry, so they are kept per extension for the session
//! and written beside the preferences: the first listing of a run then needs no Shell call per
//! extension, and the Type column is right on the first frame. What came from there is asked
//! again behind the listing, as a program may have been installed since.
use crate::{
    locale::{Text, tr},
    shell::types::{self, Suffix},
};
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    path::Path,
    sync::{
        Arc, LazyLock, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST,
};

const FILE: &str = "types.txt";
const PATIENCE: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Type {
    pub name: Arc<str>,
    pub suffix: Suffix,
}

struct Known {
    kind: Type,
    /// Of an earlier run, and used in this one.
    old: Option<bool>,
}

static KNOWN: LazyLock<Mutex<HashMap<OsString, Known>>> = LazyLock::new(|| {
    let records = crate::cache::Records::load(FILE);
    let known = records.iter().filter_map(|(extension, value)| {
        let known = Known {
            kind: Type::read(value)?,
            old: Some(false),
        };
        Some((OsString::from(extension.as_str()), known))
    });
    Mutex::new(known.collect())
});
static CHANGED: AtomicBool = AtomicBool::new(false);

fn known() -> MutexGuard<'static, HashMap<OsString, Known>> {
    KNOWN.lock().unwrap_or_else(|error| error.into_inner())
}

impl Type {
    fn ask(extension: &OsStr) -> Self {
        Self {
            name: types::name(extension).into(),
            suffix: Suffix::of(extension),
        }
    }

    fn write(&self) -> String {
        let Suffix {
            never,
            always,
            link,
        } = self.suffix;
        let marks = u8::from(never) | u8::from(always) << 1 | u8::from(link) << 2;
        format!("{marks}\t{}", self.name)
    }

    /// The names alone were kept before. Those are asked for anew.
    fn read(value: &str) -> Option<Self> {
        let (marks, name) = value.split_once('\t')?;
        let marks = marks.parse::<u8>().ok()?;
        Some(Self {
            name: name.into(),
            suffix: Suffix {
                never: marks & 1 != 0,
                always: marks & 2 != 0,
                link: marks & 4 != 0,
            },
        })
    }
}

/// The part of a name Windows takes for its type: what follows the last dot, also when nothing
/// comes before it, unless a space does.
pub(crate) fn extension(path: &Path) -> &OsStr {
    let whole = || {
        let name = path.file_name()?.to_str()?;
        name.rfind('.').map(|dot| &name[dot + 1..])
    };
    match path.extension() {
        Some(extension) if !extension.as_encoded_bytes().contains(&b' ') => extension,
        Some(_) => OsStr::new(""),
        None => whole()
            .filter(|tail| !tail.contains(' '))
            .map_or(OsStr::new(""), OsStr::new),
    }
}

pub(crate) fn of(path: &Path, is_dir: bool) -> Type {
    if is_dir {
        static FOLDER: OnceLock<Arc<str>> = OnceLock::new();
        return Type {
            name: FOLDER.get_or_init(|| tr(Text::FileFolder).into()).clone(),
            suffix: Suffix::default(),
        };
    }
    let ext = extension(path);
    let lower;
    let extension = if ext.as_encoded_bytes().iter().any(u8::is_ascii_uppercase) {
        lower = ext.to_ascii_lowercase();
        lower.as_os_str()
    } else {
        ext
    };
    if let Some(known) = known().get_mut(extension) {
        known.old = known.old.map(|_| true);
        return known.kind.clone();
    }
    let kind = Type::ask(extension);
    let fresh = Known {
        kind: kind.clone(),
        old: None,
    };
    known().insert(extension.to_owned(), fresh);
    CHANGED.store(true, Ordering::Relaxed);
    kind
}

/// After a listing: write what it added, and ask Windows again for what an earlier run knew.
pub(super) fn listed() {
    let used: Vec<_> = known()
        .iter_mut()
        .filter(|(_, known)| known.old == Some(true))
        .map(|(extension, known)| {
            known.old = None;
            (extension.clone(), known.kind.clone())
        })
        .collect();
    if used.is_empty() {
        save();
        return;
    }
    std::thread::spawn(move || {
        // The first pictures of the folder come first.
        std::thread::sleep(PATIENCE);
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
        }
        let _apartment = crate::shell::Apartment::initialize().ok();
        for (extension, kind) in used {
            let now = Type::ask(&extension);
            if now != kind {
                known().insert(
                    extension,
                    Known {
                        kind: now,
                        old: None,
                    },
                );
                CHANGED.store(true, Ordering::Relaxed);
            }
        }
        save();
    });
}

fn save() {
    if !CHANGED.swap(false, Ordering::Relaxed) {
        return;
    }
    let mut records = crate::cache::Records::default();
    for (extension, known) in known().iter() {
        records.insert(extension.to_string_lossy().into_owned(), known.kind.write());
    }
    if !records.is_empty() {
        records.save(FILE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_type_is_read_as_it_was_written() {
        for (never, always, link) in [
            (false, false, false),
            (true, false, true),
            (false, true, false),
        ] {
            let kind = Type {
                name: "Text\tDocument".into(),
                suffix: Suffix {
                    never,
                    always,
                    link,
                },
            };
            assert_eq!(Type::read(&kind.write()), Some(kind));
        }
        assert_eq!(Type::read("Text Document"), None);
    }

    #[test]
    fn a_type_an_earlier_run_knew_is_asked_for_again_behind_the_listing() {
        let extension = OsString::from("rsexplorer-installed-since");
        let old = Type {
            name: "What it was".into(),
            suffix: Suffix::default(),
        };
        let kept = Known {
            kind: old.clone(),
            old: Some(false),
        };
        known().insert(extension.clone(), kept);
        let file = Path::new("a.rsexplorer-installed-since");
        // The first listing has it at once, and Windows' own answer is there soon after.
        assert_eq!(of(file, false), old);
        listed();
        let now = Type::ask(&extension);
        assert!(now != old && now.suffix.always);
        for _ in 0..500 {
            if of(file, false) == now {
                return;
            }
            std::thread::sleep(PATIENCE / 50);
        }
        panic!("still {:?}", of(file, false));
    }
}
