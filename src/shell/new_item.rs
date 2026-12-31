//! The Shell decides which entries and labels go in New. RSExplorer creates
//! plain files itself so it knows the exact path to select and rename. App
//! commands, handlers and shell-relative templates stay with Windows.
use crate::locale::{Text, tr, trf};
use std::{path::PathBuf, sync::Arc};
use windows::{
    Win32::{System::Environment::ExpandEnvironmentStringsW, UI::Shell::SHLoadIndirectString},
    core::HSTRING,
};
use winreg::{HKCR, RegKey, enums::REG_EXPAND_SZ, types::FromRegValue};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Empty,
    Template(PathBuf),
    Bytes(Arc<[u8]>),
    Registered(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NewType {
    Folder,
    /// The one thing that can be made in Libraries.
    Library,
    File {
        label: String,
        name: String,
        extension: String,
        source: Source,
        icon: Option<String>,
    },
}

impl NewType {
    pub(crate) fn label(&self) -> &str {
        match self {
            Self::Folder => tr(Text::Folder),
            Self::Library => tr(Text::Library),
            Self::File { label, .. } => label,
        }
    }
    pub(super) fn default_name(&self) -> String {
        match self {
            Self::Folder => tr(Text::NewFolder).into(),
            Self::Library => tr(Text::NewLibrary).into(),
            Self::File {
                name, extension, ..
            } => format!("{name}.{extension}"),
        }
    }
    pub(crate) fn extension(&self) -> Option<&str> {
        match self {
            Self::Folder => None,
            Self::Library => Some("library-ms"),
            Self::File { extension, .. } => Some(extension),
        }
    }
    pub(crate) fn icon(&self) -> Option<&str> {
        match self {
            Self::Folder | Self::Library => None,
            Self::File { icon, .. } => icon.as_deref(),
        }
    }
}

/// A text in the registry, with what it refers to put in.
pub(crate) fn value(key: &RegKey, name: &str) -> Option<String> {
    let raw = key.get_raw_value(name).ok()?;
    let mut text = String::from_reg_value(&raw)
        .ok()
        .filter(|s| !s.is_empty())?;
    if raw.vtype == REG_EXPAND_SZ {
        let source = HSTRING::from(&text);
        let n = unsafe { ExpandEnvironmentStringsW(&source, None) };
        if n == 0 || n > 32768 {
            return None;
        }
        let mut result = vec![0u16; n as usize];
        let written = unsafe { ExpandEnvironmentStringsW(&source, Some(&mut result)) };
        if written == 0 || written > n {
            return None;
        }
        text = String::from_utf16_lossy(&result[..written as usize - 1]);
    }
    if text.starts_with('@') {
        let mut result = [0u16; 1024];
        unsafe { SHLoadIndirectString(&HSTRING::from(text), &mut result, None) }.ok()?;
        let end = result.iter().position(|&u| u == 0)?;
        text = String::from_utf16_lossy(&result[..end]);
    }
    Some(text)
}

fn registration(extension: &str) -> Option<RegKey> {
    let key = HKCR.open_subkey(format!(".{extension}")).ok()?;
    value(&key, "")
        .and_then(|id| key.open_subkey(format!(r"{id}\ShellNew")).ok())
        .or_else(|| key.open_subkey("ShellNew").ok())
}

fn source(verb: &str, key: Option<&RegKey>) -> Source {
    let registered = || Source::Registered(verb.to_owned());
    if let Some(key) = key {
        let has = |name| key.get_raw_value(name).is_ok();
        if has("Command") || has("Handler") {
            return registered();
        }
        if let Some(template) = value(key, "FileName").or_else(|| value(key, "Template")) {
            let path = PathBuf::from(template);
            return if path.is_absolute() && super::content::local_drive(&path) && path.is_file() {
                Source::Template(path)
            } else {
                registered()
            };
        }
        if let Ok(data) = key.get_raw_value("Data") {
            return Source::Bytes(data.bytes.into());
        }
        if has("NullFile") {
            return Source::Empty;
        }
    }
    match verb {
        ".txt" | ".bmp" => Source::Empty,
        _ => registered(),
    }
}

fn file(verb: String, label: String) -> Option<NewType> {
    let extension = if verb.eq_ignore_ascii_case("NewLink") {
        "lnk".into()
    } else {
        verb.strip_prefix('.')?.to_ascii_lowercase()
    };
    if extension.is_empty() || extension.contains(['\\', '/', ':']) || extension == "library-ms" {
        return None;
    }
    let key = registration(&extension);
    let name = key
        .as_ref()
        .and_then(|key| value(key, "ItemName"))
        .unwrap_or_else(|| trf(Text::NewNamed, &[&label]));
    let icon = key.as_ref().and_then(|key| value(key, "IconPath"));
    let source = source(&verb, key.as_ref());
    Some(NewType::File {
        label,
        name,
        extension,
        source,
        icon,
    })
}

pub(crate) fn new_types() -> Vec<NewType> {
    let _apt = super::Apartment::ole().ok();
    let rows = _apt
        .as_ref()
        .and_then(|_| super::items::new_entries(&std::env::temp_dir()).ok())
        .filter(|rows| !rows.is_empty())
        .unwrap_or_else(|| {
            vec![
                ("NewLink".into(), tr(Text::Shortcut).into()),
                (".bmp".into(), tr(Text::BitmapImage).into()),
                (
                    ".txt".into(),
                    crate::listing::types::of(std::path::Path::new("a.txt"), false)
                        .name
                        .to_string(),
                ),
            ]
        });
    rows.into_iter()
        .filter_map(|(verb, label)| file(verb, label))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn localized_labels_do_not_define_the_verb() {
        let item = file(".test-unknown-to-rsexplorer".into(), "A label".into()).unwrap();
        assert!(
            matches!(item,NewType::File{source:Source::Registered(verb),..} if verb==".test-unknown-to-rsexplorer")
        );
        assert!(file("not a creation verb".into(), "Text".into()).is_none());
        assert!(file(".foo/bar".into(), "Invalid extension".into()).is_none());
        assert_eq!(
            file("NewLink".into(), "Shortcut".into())
                .unwrap()
                .extension(),
            Some("lnk")
        );
    }

    #[test]
    #[ignore = "Read the native Windows New menu and verify command resolution without invoking it"]
    fn shell_entries_are_identified_by_their_canonical_verbs() {
        let _apt = super::super::Apartment::ole().unwrap();
        let folder = std::env::temp_dir();
        let rows = super::super::items::new_entries(&folder).unwrap();
        assert!(rows.iter().any(|(id, _)| id == "NewFolder"));
        let types = new_types();
        for (id, name) in rows {
            let Some(ty) = file(id, name) else {
                continue;
            };
            assert!(types.contains(&ty));
        }
        assert!(
            super::super::items::invoke_new(&folder, ".rsexplorer-nonexistent-type-17", None)
                .is_err()
        );
    }
}
