//! Files that take other files. Programs and scripts open what is dropped on them, and a shortcut
//! passes it on to where it leads. Windows registers a drop handler with each such type.
use crate::shell::{items::offers, shortcut};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
};
use windows::{
    Win32::UI::Shell::{ASSOCF_OPEN_BYEXENAME, ASSOCSTR_FRIENDLYAPPNAME, AssocQueryStringW},
    core::{GUID, HSTRING, PWSTR},
};
use winreg::HKCR;

/// Starts a program with the files, and says so at the pointer. A script host's own handler
/// says nothing.
const PROGRAM: GUID = GUID::from_u128(0x86c86720_42a0_1069_a2e8_08002b30309d);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Handler {
    Program,
    Script,
}

pub(super) enum Receiver {
    Folder(PathBuf),
    /// What it is called at the pointer, if it is named there.
    Program(Option<String>),
}

/// The handler of a type. Types are few and every row asks, so each is looked up once.
fn handler(path: &Path) -> Option<Handler> {
    static KNOWN: Mutex<Option<HashMap<String, Option<Handler>>>> = Mutex::new(None);
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let mut known = KNOWN.lock().unwrap_or_else(|error| error.into_inner());
    let known = known.get_or_insert_default();
    if let Some(handler) = known.get(&extension) {
        return *handler;
    }
    let handler = offers::progid(&extension)
        .and_then(|class| {
            HKCR.open_subkey(format!(r"{class}\shellex\DropHandler"))
                .ok()
        })
        .and_then(|key| key.get_value::<String, _>("").ok())
        .and_then(|id| GUID::try_from(id.trim_matches(['{', '}'])).ok())
        .map(|id| {
            if id == PROGRAM {
                Handler::Program
            } else {
                Handler::Script
            }
        });
    known.insert(extension, handler);
    handler
}

/// Whether a file could take others. Where a shortcut leads is only read once something is held
/// over it.
pub(crate) fn takes_files(path: &Path) -> bool {
    shortcut::is_link(path) || handler(path).is_some()
}

/// The name in a program's own description, as Windows shows it.
fn program_name(path: &Path) -> String {
    let mut text = [0u16; 512];
    let mut length = text.len() as u32;
    let found = unsafe {
        AssocQueryStringW(
            ASSOCF_OPEN_BYEXENAME,
            ASSOCSTR_FRIENDLYAPPNAME,
            &HSTRING::from(path),
            None,
            Some(PWSTR(text.as_mut_ptr())),
            &mut length,
        )
    }
    .is_ok();
    let end = text.iter().position(|&unit| unit == 0).unwrap_or(0);
    if found && end > 0 {
        String::from_utf16_lossy(&text[..end])
    } else {
        super::place_name(path).to_string()
    }
}

impl Receiver {
    pub(super) fn of(path: &Path) -> Option<Self> {
        let target;
        let program = if shortcut::is_link(path) {
            target = shortcut::target(path)?;
            if target.is_dir() {
                return Some(Self::Folder(target));
            }
            if !target.is_file() {
                return None;
            }
            &target
        } else {
            path
        };
        let named = handler(program)? == Handler::Program;
        Some(Self::Program(named.then(|| program_name(program))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_scripts_and_links_take_files() {
        for (name, takes) in [
            ("a.exe", true),
            ("a.BAT", true),
            ("a.cmd", true),
            ("a.lnk", true),
            ("a.txt", false),
            ("a.dll", false),
            ("a", false),
        ] {
            assert_eq!(takes_files(Path::new(name)), takes, "{name}");
        }
        assert!(Receiver::of(Path::new(r"C:\missing\a.lnk")).is_none());
    }

    #[test]
    fn a_program_is_called_what_windows_calls_it() {
        // As its callers have. Without it Windows knows only the names it was asked for before.
        let _apartment = crate::shell::Apartment::ole().unwrap();
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let Some(Receiver::Program(Some(name))) = Receiver::of(&system.join("where.exe")) else {
            panic!("where.exe takes files");
        };
        assert!(!name.is_empty() && name != "where.exe", "{name}");
        let Some(Receiver::Program(Some(name))) = Receiver::of(Path::new(r"C:\x\run.bat")) else {
            panic!("a batch file takes files");
        };
        assert_eq!(name, "run.bat");
    }
}
