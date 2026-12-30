//! The words in a file, as the filter Windows has for its type tells them. Explorer searches
//! these: a type without a filter has no contents to search, whatever is in the file, and a
//! filter leaves out what is not text, such as the tags of a web page.
use super::shell_item;
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::{
    Win32::{
        Storage::IndexServer::{
            CHUNK_NO_BREAK, CHUNK_TEXT, FILTER_E_EMBEDDING_UNAVAILABLE, FILTER_E_LINK_UNAVAILABLE,
            FILTER_S_LAST_TEXT, IFILTER_INIT_APPLY_INDEX_ATTRIBUTES,
            IFILTER_INIT_APPLY_OTHER_ATTRIBUTES, IFILTER_INIT_CANON_HYPHENS,
            IFILTER_INIT_CANON_PARAGRAPHS, IFILTER_INIT_CANON_SPACES,
            IFILTER_INIT_HARD_LINE_BREAKS, IFilter, STAT_CHUNK,
        },
        System::Com::{
            CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistStream, STGM_READ,
            StructuredStorage::CreateStreamOnHGlobal,
        },
        UI::Shell::{BHID_Filter, PropertiesSystem::IInitializeWithStream, SHCreateMemStream},
    },
    core::{GUID, Interface, PWSTR},
};

/// The text of a file or of something in an archive, by its name in the Shell. `None` if Windows
/// has no filter for it or cannot read it.
pub(crate) fn text(path: &Path, cancel: &AtomicBool) -> Option<Vec<u16>> {
    let item = shell_item(path).ok()?;
    let filter: IFilter = unsafe { item.BindToHandler(None, &BHID_Filter) }.ok()?;
    read(&filter, cancel)
}

/// The text of a file that is only in memory. `None` in the middle if its filter has to be asked
/// for by name instead.
pub(crate) fn text_of(name: &OsStr, bytes: &[u8], cancel: &AtomicBool) -> Option<Option<Vec<u16>>> {
    let filter = match registered(Path::new(name).extension()?) {
        Registered::Filter(class) => class,
        Registered::None => return Some(None),
        Registered::Elsewhere => return None,
    };
    let filter: IFilter = unsafe { CoCreateInstance(&filter, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let stream = if bytes.is_empty() {
        unsafe { CreateStreamOnHGlobal(Default::default(), true) }.ok()?
    } else {
        unsafe { SHCreateMemStream(Some(bytes)) }?
    };
    let loaded = match filter.cast::<IInitializeWithStream>() {
        Ok(target) => unsafe { target.Initialize(&stream, STGM_READ.0) },
        Err(_) => filter
            .cast::<IPersistStream>()
            .and_then(|target| unsafe { target.Load(&stream) }),
    };
    loaded.ok()?;
    Some(read(&filter, cancel))
}

#[derive(Clone, Copy)]
enum Registered {
    Filter(GUID),
    None,
    /// Under the class or the program the type belongs to, which the Shell looks through.
    Elsewhere,
}

/// The filter registered for an extension. It cannot change during a search.
fn registered(extension: &OsStr) -> Registered {
    static KNOWN: Mutex<Option<HashMap<OsString, Registered>>> = Mutex::new(None);
    let extension = extension.to_ascii_lowercase();
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    *known
        .get_or_insert_default()
        .entry(extension)
        .or_insert_with_key(|extension| lookup(extension).unwrap_or(Registered::Elsewhere))
}

fn lookup(extension: &OsStr) -> Option<Registered> {
    use winreg::{RegKey, enums::HKEY_CLASSES_ROOT};
    let root = RegKey::predef(HKEY_CLASSES_ROOT);
    let value = |path: String| -> Option<String> {
        root.open_subkey(path).ok()?.get_value::<String, _>("").ok()
    };
    let handler = value(format!(r".{}\PersistentHandler", extension.to_str()?))?;
    let filter = value(format!(
        r"CLSID\{handler}\PersistentAddinsRegistered\{{{:?}}}",
        IFilter::IID
    ));
    Some(match filter {
        Some(class) => Registered::Filter(GUID::try_from(class.trim_matches(['{', '}'])).ok()?),
        None => Registered::None,
    })
}

fn read(filter: &IFilter, cancel: &AtomicBool) -> Option<Vec<u16>> {
    let flags = [
        IFILTER_INIT_CANON_PARAGRAPHS,
        IFILTER_INIT_HARD_LINE_BREAKS,
        IFILTER_INIT_CANON_HYPHENS,
        IFILTER_INIT_CANON_SPACES,
        IFILTER_INIT_APPLY_INDEX_ATTRIBUTES,
        IFILTER_INIT_APPLY_OTHER_ATTRIBUTES,
    ]
    .iter()
    .fold(0, |all, flag| all | flag.0 as u32);
    let mut more = 0;
    if unsafe { filter.Init(flags, &[], &mut more) } < 0 {
        return None;
    }
    let mut text = Vec::new();
    let mut buffer = [0u16; 4096];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let mut chunk = STAT_CHUNK::default();
        let result = unsafe { filter.GetChunk(&mut chunk) };
        if result < 0 {
            if [
                FILTER_E_EMBEDDING_UNAVAILABLE.0,
                FILTER_E_LINK_UNAVAILABLE.0,
            ]
            .contains(&result)
            {
                continue;
            }
            // The end, or a damaged file. What came before it counts either way.
            return Some(text);
        }
        if chunk.flags.0 & CHUNK_TEXT.0 == 0 {
            continue;
        }
        if chunk.breakType != CHUNK_NO_BREAK {
            text.push(u16::from(b' '));
        }
        loop {
            let mut length = buffer.len() as u32;
            let result = unsafe { filter.GetText(&mut length, PWSTR(buffer.as_mut_ptr())) };
            if result < 0 {
                break;
            }
            let length = (length as usize).min(buffer.len());
            text.extend_from_slice(&buffer[..length]);
            if result == FILTER_S_LAST_TEXT.0 || length == 0 {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::zip::tests::{Scratch, item, pack};

    #[test]
    fn a_type_has_the_text_its_filter_gives() {
        let _apartment = crate::shell::Apartment::ole().unwrap();
        let scratch = Scratch::new("filter");
        let stop = AtomicBool::new(false);
        let page = "<html><body title=\"attribute\">words of a page</body></html>";
        let long = format!("{} last", "line ".repeat(300_000));
        let files = [
            ("plain.txt", "plain words", Some("plain words")),
            ("page.html", page, Some("words of a page")),
            ("long.txt", long.as_str(), Some("last")),
            ("empty.txt", "", Some("")),
            ("unknown.rsexplorer-type", "plain words", None),
        ];
        for (name, content, expected) in files {
            let path = scratch.0.join(name);
            std::fs::write(&path, content).unwrap();
            let archive = scratch.0.join("pack.zip");
            pack(&archive, b"", &[item(name, content)]);
            let memory = text_of(OsStr::new(name), content.as_bytes(), &stop);
            for found in [
                text(&path, &stop),
                text(&archive.join(name), &stop),
                memory.unwrap_or_else(|| text(&path, &stop)),
            ] {
                let found = found.map(|text| String::from_utf16_lossy(&text));
                match expected {
                    Some(words) => {
                        let found = found.unwrap_or_else(|| panic!("{name} has no text"));
                        assert!(found.contains(words), "{name}: {found:.80}");
                        assert!(!found.contains("attribute"));
                    }
                    None => assert_eq!(found, None, "{name}"),
                }
            }
        }
    }
}
