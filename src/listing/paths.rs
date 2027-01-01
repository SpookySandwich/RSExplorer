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
