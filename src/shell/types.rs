//! What Windows has registered for a type of file. Nothing on disk is opened for it.
use crate::locale::{Text, tr, trf};
use std::ffi::OsStr;
use windows::{
    Win32::{
        Storage::FileSystem::FILE_ATTRIBUTE_NORMAL,
        System::Registry::{REG_VALUE_TYPE, RegCloseKey, RegQueryValueExW},
        UI::Shell::{
            ASSOCF_INIT_IGNOREUNKNOWN, ASSOCF_NONE, ASSOCKEY_CLASS, ASSOCSTR_PROGID, AssocCreate,
            AssocGetPerceivedType, CLSID_QueryAssociations,
            Common::{PERCEIVED, PERCEIVED_TYPE_SYSTEM},
            IQueryAssociations, SHFILEINFOW, SHGFI_TYPENAME, SHGFI_USEFILEATTRIBUTES,
            SHGetFileInfoW,
        },
    },
    core::{HSTRING, PCWSTR, PWSTR, w},
};

/// Whether a file's extension belongs to the name that File Explorer shows, beyond what the user
/// has set for all files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Suffix {
    /// Left out even when extensions are shown, as for shortcuts.
    pub never: bool,
    /// Shown even when they are hidden: of a type Windows does not know, and of its own parts.
    pub always: bool,
    /// A shortcut, which has the arrow on its picture.
    pub link: bool,
}

impl Suffix {
    pub(crate) fn of(extension: &OsStr) -> Self {
        const UNKNOWN: Suffix = Suffix {
            never: false,
            always: true,
            link: false,
        };
        if extension.is_empty() {
            return UNKNOWN;
        }
        let dotted = HSTRING::from(format!(".{}", extension.to_string_lossy()));
        let flags = ASSOCF_INIT_IGNOREUNKNOWN;
        // SAFETY: the buffers and the key belong to this call, and the key is closed below.
        unsafe {
            // One look at the registry answers both questions.
            let Ok(known) = AssocCreate::<IQueryAssociations>(CLSID_QueryAssociations) else {
                return UNKNOWN;
            };
            if known.Init(flags, &dotted, None, None).is_err() {
                return UNKNOWN;
            }
            // An extension can have a key of its own without anything that says what it is.
            let (mut id, mut length) = ([0u16; 256], 256u32);
            let id = PWSTR(id.as_mut_ptr());
            if known
                .GetString(ASSOCF_NONE, ASSOCSTR_PROGID, None, Some(id), &mut length)
                .is_err()
            {
                return UNKNOWN;
            }
            let Ok(class) = known.GetKey(ASSOCF_NONE, ASSOCKEY_CLASS, None) else {
                return UNKNOWN;
            };
            let marked = |name: PCWSTR| {
                let kind = None::<*mut REG_VALUE_TYPE>;
                RegQueryValueExW(class, name, None, kind, None, None).is_ok()
            };
            let (mut perceived, mut source) = (PERCEIVED::default(), 0);
            let system = AssocGetPerceivedType(&dotted, &mut perceived, &mut source, None).is_ok()
                && perceived == PERCEIVED_TYPE_SYSTEM;
            let suffix = Self {
                never: marked(w!("NeverShowExt")),
                always: system || marked(w!("AlwaysShowExt")),
                link: marked(w!("IsShortcut")),
            };
            let _ = RegCloseKey(class);
            suffix
        }
    }
}

/// The Windows Shell's registered description for an extension, which is what Explorer's
/// Type column shows: "Markdown Source File", "LOCK File", "Toml Source File".
pub(crate) fn name(extension: &OsStr) -> String {
    let probe = if extension.is_empty() {
        "probe".to_owned()
    } else {
        format!("probe.{}", extension.to_string_lossy())
    };
    let mut info = SHFILEINFOW::default();
    // The attributes flag makes this a registry lookup.
    let found = unsafe {
        SHGetFileInfoW(
            &HSTRING::from(probe),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_TYPENAME | SHGFI_USEFILEATTRIBUTES,
        )
    };
    let length = info.szTypeName.iter().position(|&unit| unit == 0);
    let length = length.unwrap_or(info.szTypeName.len());
    if found != 0 && length > 0 {
        return String::from_utf16_lossy(&info.szTypeName[..length]);
    }
    if extension.is_empty() {
        return tr(Text::File).to_owned();
    }
    trf(
        Text::FileOfType,
        &[&extension.to_string_lossy().to_uppercase()],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    /// What File Explorer shows with extensions hidden and with them shown, on any Windows.
    #[test]
    fn windows_says_which_extensions_belong_to_the_name() {
        let of = |extension: &str| Suffix::of(OsStr::new(extension));
        let link = Suffix {
            never: true,
            always: false,
            link: true,
        };
        assert_eq!((of("lnk"), of("url")), (link, link));
        assert_eq!(of("txt"), Suffix::default());
        for shown in ["", "dll", "sys", "cpl", "rsexplorer-unheard-of"] {
            let suffix = of(shown);
            assert!(suffix.always && !suffix.never && !suffix.link, "{shown}");
        }
        for named in ["library-ms", "search-ms"] {
            assert!(of(named).never && !of(named).link, "{named}");
        }
        // A script's settings have the arrow, and are named in full.
        assert!(of("wsh").link && !of("wsh").never);
    }
}
