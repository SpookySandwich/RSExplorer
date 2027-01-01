//! What the preview pane shows for a file, decided from the same registrations
//! as File Explorer's.
use super::protocol::LARGEST;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::Path,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::{
    Win32::{
        System::Com::{CLSIDFromString, IStream},
        UI::Shell::{
            ASSOCDATA_VALUE, ASSOCF_NONE, ASSOCSTR_SHELLEXTENSION, BHID_AssociationArray,
            BHID_Stream, IQueryAssociations, IShellItem, SHCreateItemFromParsingName,
            SHLoadIndirectString,
        },
    },
    core::{GUID, HSTRING, PCWSTR, PWSTR, w},
};
use winreg::enums::{HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const HANDLERS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\PreviewHandlers";

pub(crate) enum Kind {
    /// The handler draws the file.
    Handler {
        class: GUID,
        /// Whether it may run at low integrity, as it does unless it opts out.
        low: bool,
        /// Whether it may read a file from the Internet without being asked to.
        careful: bool,
    },
    /// The type has pictures of its own, which the pane draws.
    Picture(Treatment),
    Nothing,
}

/// The frame Windows has registered for a type's pictures.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Treatment {
    /// Types that don't ask for one, such as a song's cover.
    Bare,
    Photo,
    Film,
}

fn open(root: winreg::HKEY, path: &str) -> Option<winreg::RegKey> {
    winreg::RegKey::predef(root).open_subkey(path).ok()
}

fn number(root: winreg::HKEY, path: &str, value: &str) -> Option<u32> {
    open(root, path)?.get_value(value).ok()
}

/// Folder Options' "Show preview handlers in preview pane".
fn wanted() -> bool {
    number(HKEY_CURRENT_USER, ADVANCED, "ShowPreviewHandlers")
        .or_else(|| number(HKEY_LOCAL_MACHINE, ADVANCED, "DefaultValue"))
        != Some(0)
}

/// A handler counts only while Windows lists it.
fn listed(class: &str) -> bool {
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .any(|root| open(root, HANDLERS).is_some_and(|key| key.get_raw_value(class).is_ok()))
}

fn registered(item: &IQueryAssociations, interface: PCWSTR) -> Option<String> {
    let mut class = [0u16; 64];
    let mut length = class.len() as u32;
    // The buffer and its length describe the same local array.
    unsafe {
        item.GetString(
            ASSOCF_NONE,
            ASSOCSTR_SHELLEXTENSION,
            interface,
            Some(PWSTR(class.as_mut_ptr())),
            &mut length,
        )
    }
    .ok()?;
    let end = class.iter().position(|&c| c == 0)?;
    (end > 0).then(|| String::from_utf16_lossy(&class[..end]))
}

fn treatment(item: &IQueryAssociations) -> Treatment {
    let mut value = 0u32;
    let mut length = size_of::<u32>() as u32;
    // The buffer and its length describe the same local number.
    let found = unsafe {
        item.GetData(
            ASSOCF_NONE,
            ASSOCDATA_VALUE,
            w!("Treatment"),
            Some((&raw mut value).cast()),
            Some(&mut length),
        )
    };
    match (found, value) {
        (Err(_), _) | (_, 0) => Treatment::Bare,
        (_, 3) => Treatment::Film,
        _ => Treatment::Photo,
    }
}

fn associations(path: &Path) -> Option<IQueryAssociations> {
    let wide = crate::shell::shell_path(path).ok()?;
    unsafe {
        SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None)
            .and_then(|item| item.BindToHandler(None, &BHID_AssociationArray))
    }
    .ok()
}

/// Whether something is registered that makes pictures of this type.
fn has_pictures(item: &IQueryAssociations) -> bool {
    [
        w!("{e357fccd-a995-4576-b01f-234630154e96}"),
        w!("{BB2E617C-0920-11d1-9A0B-00C04FC2D6C1}"),
    ]
    .into_iter()
    .any(|interface| registered(item, interface).is_some())
}

/// What `pictured` found, by extension.
static PICTURED: Mutex<BTreeMap<OsString, bool>> = Mutex::new(BTreeMap::new());

fn extension(path: &Path) -> OsString {
    path.extension().unwrap_or_default().to_ascii_lowercase()
}

/// Whether files of this type may have a picture. This asks Windows, so never
/// call it from the window's thread.
pub(crate) fn pictured(path: &Path) -> bool {
    let found = associations(path).is_some_and(|item| has_pictures(&item));
    let mut known = PICTURED.lock().unwrap_or_else(PoisonError::into_inner);
    known.insert(extension(path), found);
    found
}

/// The same without asking, once a file of the type has been seen.
pub(crate) fn known_pictured(path: &Path) -> Option<bool> {
    let known = PICTURED.lock().unwrap_or_else(PoisonError::into_inner);
    known.get(&extension(path)).copied()
}

/// Ask the item itself rather than its extension. A type is also found through
/// the program the user chose for it, and what a compressed folder holds has
/// fewer registrations than the same file on a disk.
pub(crate) fn kind(path: &Path) -> Kind {
    let Some(item) = associations(path) else {
        return Kind::Nothing;
    };
    if wanted()
        && let Some(id) = registered(&item, w!("{8895b1c6-b41f-4c1c-a562-0d564250836f}"))
        && listed(&id)
        && let Ok(class) = unsafe { CLSIDFromString(&HSTRING::from(&id)) }
    {
        return Kind::Handler {
            class,
            low: number(
                HKEY_LOCAL_MACHINE,
                &format!(r"Software\Classes\CLSID\{id}"),
                "DisableLowILProcessIsolation",
            )
            .is_none_or(|off| off == 0),
            careful: number(
                HKEY_CLASSES_ROOT,
                &format!(r"CLSID\{id}"),
                "AutomaticallyPreviewUntrustedFiles",
            )
            .is_none_or(|on| on == 0),
        };
    }
    // A type with a picture leaves the pane blank when the file has none to
    // give, such as a song without a cover. Only the others are explained.
    if has_pictures(&item) {
        Kind::Picture(treatment(&item))
    } else {
        Kind::Nothing
    }
}

/// What is in a file inside a compressed folder, from the Shell itself.
pub(crate) fn unpacked(path: &Path, cancel: &AtomicBool) -> Option<Arc<[u8]>> {
    let wide = crate::shell::shell_path(path).ok()?;
    let mut contents = Vec::new();
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        let stream: IStream = item.BindToHandler(None, &BHID_Stream).ok()?;
        let mut chunk = vec![0u8; 256 * 1024];
        loop {
            let mut read = 0;
            stream
                .Read(
                    chunk.as_mut_ptr().cast(),
                    chunk.len() as u32,
                    Some(&mut read),
                )
                .ok()
                .ok()?;
            if read == 0 {
                return Some(contents.into());
            }
            contents.extend_from_slice(&chunk[..read as usize]);
            if contents.len() > LARGEST || cancel.load(Ordering::Relaxed) {
                return None;
            }
        }
    }
}

/// The handler's own name, for the sentence that blames it.
pub(crate) fn name(class: &GUID) -> Option<String> {
    let raw: String = open(
        HKEY_LOCAL_MACHINE,
        &format!(r"Software\Classes\CLSID\{{{class:?}}}"),
    )?
    .get_value("DisplayName")
    .ok()?;
    let mut text = [0u16; 260];
    unsafe { SHLoadIndirectString(&HSTRING::from(&raw), &mut text, None) }.ok()?;
    let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
    (end > 0).then(|| String::from_utf16_lossy(&text[..end]))
}

/// Whether Windows marked the file as coming from the Internet or a
/// restricted site. A mark that names no such zone doesn't stop a preview.
pub(crate) fn untrusted(path: &Path) -> bool {
    use std::io::Read;
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    let mut bytes = Vec::new();
    std::fs::File::open(stream)
        .and_then(|file| file.take(4096).read_to_end(&mut bytes))
        .is_ok()
        && crate::shell::content::decode_text(&bytes, false).is_some_and(|mark| outside(&mark))
}

fn outside(mark: &str) -> bool {
    let mut transfer = false;
    mark.lines().map(str::trim).any(|line| {
        if line.starts_with('[') {
            transfer = line.eq_ignore_ascii_case("[ZoneTransfer]");
            return false;
        }
        transfer
            && line.split_once('=').is_some_and(|(key, value)| {
                key.trim().eq_ignore_ascii_case("ZoneId")
                    && value.trim().parse::<u32>().is_ok_and(|zone| zone >= 3)
            })
    })
}
