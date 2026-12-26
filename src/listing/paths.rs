//! Lexical path comparisons for lists and drag feedback. Prefix spelling may
//! change when a Shell operation reports the results of a filesystem action.
//! Preserve the spelling of individual names so case-sensitive directories,
//! verbatim components and unpaired UTF-16 code units still work.

use std::{
    ffi::{OsStr, OsString},
    hash::{Hash, Hasher},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Component, Path, PathBuf, Prefix},
};

use windows::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};

use super::Entry;

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
enum Part<'a> {
    Drive(u8),
    Share(&'a OsStr, &'a OsStr),
    Literal(Component<'a>),
}

impl<'a> From<Component<'a>> for Part<'a> {
    fn from(component: Component<'a>) -> Self {
        if let Component::Prefix(prefix) = component {
            match prefix.kind() {
                Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => return Self::Drive(drive),
                Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                    return Self::Share(server, share);
                }
                _ => {}
            }
        }
        Self::Literal(component)
    }
}

impl Part<'_> {
    fn windows_eq(self, other: Self) -> bool {
        self == other
            || match (self, other) {
                (Self::Share(a, b), Self::Share(c, d)) => ordinal(a, c) && ordinal(b, d),
                (Self::Literal(Component::Normal(a)), Self::Literal(Component::Normal(b))) => {
                    ordinal(a, b)
                }
                _ => false,
            }
    }
}

fn ordinal(a: &OsStr, b: &OsStr) -> bool {
    if a.eq_ignore_ascii_case(b) {
        return true;
    }
    if a.is_ascii() && b.is_ascii() {
        return false;
    }
    let a = a.encode_wide().collect::<Vec<_>>();
    let b = b.encode_wide().collect::<Vec<_>>();
    unsafe { CompareStringOrdinal(&a, &b, true) == CSTR_EQUAL }
}

fn parts(path: &Path) -> impl Iterator<Item = Part<'_>> {
    path.components().map(Part::from)
}

/// The Linux namespace exposes each distribution as a UNC share. Keep the
/// original path for I/O and address editing, including its server spelling.
pub(crate) fn wsl_distribution(path: &Path) -> Option<&OsStr> {
    let Component::Prefix(prefix) = path.components().next()? else {
        return None;
    };
    let (Prefix::UNC(host, distro) | Prefix::VerbatimUNC(host, distro)) = prefix.kind() else {
        return None;
    };
    (!distro.is_empty()
        && (host.eq_ignore_ascii_case("wsl.localhost") || host.eq_ignore_ascii_case("wsl$")))
    .then_some(distro)
}

pub(crate) fn wsl_root(path: &Path) -> Option<&OsStr> {
    wsl_distribution(path).filter(|_| path.parent().is_none())
}

/// A case-preserving key shared by navigation and multi-file results.
#[derive(Clone, Copy, Debug, Eq)]
pub(crate) struct Key<'a>(pub &'a Path);
impl PartialEq for Key<'_> {
    fn eq(&self, other: &Self) -> bool {
        same_path(self.0, other.0)
    }
}
impl Hash for Key<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for part in parts(self.0) {
            part.hash(state);
        }
    }
}

pub(crate) fn same_path(path: &Path, other: &Path) -> bool {
    path == other || parts(path).eq(parts(other))
}

/// Shell hints are conservative. Do not offer an operation onto an item or
/// one of its descendants, even when a breadcrumb uses different casing.
pub(crate) fn within(path: &Path, root: &Path) -> bool {
    let mut path = parts(path);
    parts(root).all(|part| path.next().is_some_and(|actual| actual.windows_eq(part)))
}

pub(crate) fn looks_same(path: &Path, other: &Path) -> bool {
    let mut path = parts(path);
    parts(other).all(|part| path.next().is_some_and(|actual| actual.windows_eq(part)))
        && path.next().is_none()
}

pub(crate) fn same_volume(path: &Path, other: &Path) -> bool {
    match (parts(path).next(), parts(other).next()) {
        (Some(a), Some(b)) => a.windows_eq(b),
        _ => false,
    }
}

/// A Shell request to reveal a path can use different casing. Prefer an
/// exact result, and never choose between ambiguous case-sensitive siblings.
pub(crate) fn find(entries: &[Entry], wanted: &Path) -> Option<usize> {
    let mut fallback = None;
    let mut ambiguous = false;
    let name = wanted.file_name()?;
    for (index, entry) in entries.iter().enumerate() {
        let Some(candidate) = entry.path.file_name() else {
            continue;
        };
        if candidate == name && same_path(&entry.path, wanted) {
            return Some(index);
        }
        if !ambiguous && ordinal(candidate, name) && looks_same(&entry.path, wanted) {
            ambiguous = fallback.replace(index).is_some();
        }
    }
    fallback.filter(|_| !ambiguous)
}

/// A path with the names its folders have on the disk, which a typed one can spell in other
/// capitals or in their short form. This asks the disk for each of them, so it belongs on a
/// worker. What cannot be found stays as it was typed.
pub(crate) fn as_named(path: &Path) -> PathBuf {
    let mut named = PathBuf::new();
    for part in path.components() {
        let found = match part {
            Component::Prefix(prefix) => match prefix.kind() {
                Prefix::Disk(letter) => {
                    Some(format!("{}:", char::from(letter.to_ascii_uppercase())).into())
                }
                _ => None,
            },
            Component::Normal(name) => name_on_disk(&named.join(name)),
            _ => None,
        };
        named.push(found.as_deref().unwrap_or(part.as_os_str()));
    }
    named
}

fn name_on_disk(path: &Path) -> Option<OsString> {
    use windows::Win32::Storage::FileSystem::{
        FIND_FIRST_EX_CASE_SENSITIVE, FIND_FIRST_EX_FLAGS, FindClose, FindExInfoBasic,
        FindExSearchNameMatch, FindFirstFileExW, WIN32_FIND_DATAW,
    };
    if path
        .file_name()?
        .as_encoded_bytes()
        .iter()
        .any(|c| b"*?".contains(c))
    {
        return None;
    }
    let path = windows::core::HSTRING::from(path);
    // Folders can tell capitals apart. The very name that was typed comes first.
    [FIND_FIRST_EX_CASE_SENSITIVE, FIND_FIRST_EX_FLAGS(0)]
        .into_iter()
        .find_map(|flags| {
            let mut data = WIN32_FIND_DATAW::default();
            let found = unsafe {
                FindFirstFileExW(
                    &path,
                    FindExInfoBasic,
                    (&raw mut data).cast(),
                    FindExSearchNameMatch,
                    None,
                    flags,
                )
            }
            .ok()?;
            let _ = unsafe { FindClose(found) };
            let end = data.cFileName.iter().position(|&unit| unit == 0)?;
            (end > 0).then(|| OsString::from_wide(&data.cFileName[..end]))
        })
}

#[cfg(test)]
mod tests {
    use super::{Key, as_named, find, looks_same, same_path, same_volume, within};
    use crate::listing::Entry;
    use std::{
        collections::HashSet,
        path::{Path, PathBuf},
    };

    #[test]
    fn a_typed_path_gets_the_names_on_the_disk() {
        let base = std::env::temp_dir().join(format!("rsexplorer-names-{}", std::process::id()));
        std::fs::create_dir_all(base.join("Some Folder")).unwrap();
        let typed = base.join("sOME fOLDER").join("Not There");
        let typed = PathBuf::from(typed.to_string_lossy().replace('\\', "/"));
        let named = as_named(&typed);
        std::fs::remove_dir_all(&base).unwrap();
        assert!(
            named.ends_with(r"Some Folder\Not There"),
            "{}",
            named.display()
        );
        assert!(!named.to_string_lossy().contains('/'));
        assert_eq!(as_named(Path::new("d:/")), Path::new(r"D:\"));
    }

    #[test]
    fn matching_drive_and_share_prefixes_hash_together_without_changing_leaf_names() {
        for (plain, verbatim) in [
            (r"D:\Projects\Ω.txt", r"\\?\D:\Projects\Ω.txt"),
            (r"\\server\share\Docs\one", r"\\?\UNC\server\share\Docs\one"),
        ] {
            let (plain, verbatim) = (Path::new(plain), Path::new(verbatim));
            assert!(same_path(plain, verbatim));
            assert!(HashSet::from([Key(plain)]).contains(&Key(verbatim)));
            assert!(same_volume(verbatim, plain));
        }
        assert!(!same_path(
            Path::new(r"D:\A\test"),
            Path::new(r"\\?\D:\A\Test")
        ));
        assert!(!same_volume(
            Path::new(r"\\NAS\one"),
            Path::new(r"\\nas\two")
        ));
        assert!(within(
            Path::new(r"\\?\UNC\NAS\one\Docs\work"),
            Path::new(r"\\nas\ONE\docs")
        ));
        assert!(!within(Path::new(r"D:\Notes-old"), Path::new(r"D:\Notes")));
        assert!(!looks_same(Path::new(r"D:\foo"), Path::new(r"D:\foo\bar")));
    }

    #[test]
    fn linux_namespace_recognizes_share_roots_without_rewriting_paths() {
        use super::{wsl_distribution, wsl_root};
        for root in [
            r"\\wsl.localhost\Ubuntu",
            r"\\WSL$\Ubuntu\",
            r"\\?\UNC\wsl.localhost\Ubuntu\",
        ] {
            let path = Path::new(root);
            assert_eq!(wsl_root(path).unwrap(), "Ubuntu");
            let nested = path.join(r"home\Alice");
            assert_eq!(wsl_distribution(&nested).unwrap(), "Ubuntu");
            assert!(wsl_root(&nested).is_none());
            assert_eq!(
                nested.ancestors().last().and_then(wsl_root).unwrap(),
                "Ubuntu"
            );
        }
        for other in [
            r"\\wsl.localhost.example\Ubuntu",
            r"\\server\Ubuntu",
            r"C:\Ubuntu",
            r"\\wsl.localhost",
        ] {
            assert!(wsl_distribution(Path::new(other)).is_none());
        }
    }

    #[test]
    fn exact_result_wins_and_fallback_must_be_unambiguous() {
        let entries = [r"C:\Test\Résumé.txt", r"C:\Test\RÉSUMÉ.txt"].map(|path| {
            Entry::new(crate::listing::Record {
                path: path.into(),
                details: Default::default(),
                kind: Default::default(),
                suffix: Default::default(),
                size: None,
                is_dir: false,
                modified: None,
                sync: None,
            })
        });
        let hint = Path::new(r"\\?\C:\test\résumé.TXT");
        assert_eq!(find(&entries[..1], hint), Some(0));
        assert_eq!(find(&entries, hint), None);
        assert_eq!(
            find(&entries, Path::new(r"\\?\C:\Test\RÉSUMÉ.txt")),
            Some(1)
        );
    }
}
