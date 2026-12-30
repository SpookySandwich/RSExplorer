//! Host-provided commands for a native context menu. Shell extensions get
//! identifiers 1..=0x7fff. The upper half of the word belongs to the view.
use super::{FIRST_COMMAND, LAST_COMMAND};
use crate::shell::windows_error;
use std::mem::size_of;
use windows::Win32::Foundation::ERROR_CAN_NOT_COMPLETE;
use windows::{
    Win32::UI::{
        Shell::IContextMenu,
        WindowsAndMessaging::{
            CreatePopupMenu, DeleteMenu, DestroyMenu, GetMenuItemCount, GetMenuItemID,
            GetMenuItemInfoW, GetMenuStringW, HMENU, InsertMenuItemW, MENUITEMINFOW, MF_BYPOSITION,
            MFS_CHECKED, MFS_DISABLED, MFS_ENABLED, MFT_RADIOCHECK, MFT_SEPARATOR, MIIM_FTYPE,
            MIIM_ID, MIIM_STATE, MIIM_STRING, MIIM_SUBMENU,
        },
    },
    core::PWSTR,
};

const HOST: u32 = LAST_COMMAND + 1;

#[derive(Default)]
pub(crate) struct Model {
    pub rows: Vec<Row>,
    /// A row of the Shell that Explorer does not show here.
    pub needless: Option<String>,
    pub aliases: Vec<(&'static str, usize)>,
    /// The last rows and the folder's own commands are one group, as after Paste and Undo.
    pub joined: bool,
    /// A shortcut, and the rows it only has when it leads to a folder.
    pub linked: Option<(std::path::PathBuf, Vec<Row>)>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    None,
    Check,
    Radio,
}
pub(crate) enum Row {
    Separator,
    Action {
        label: String,
        index: usize,
        mark: Mark,
        enabled: bool,
        key: Option<char>,
    },
    /// Without rows of its own it is shown, but off.
    Branch {
        label: String,
        key: Option<char>,
        rows: Vec<Row>,
    },
}

fn caption(label: &str, mut access: Option<char>) -> Vec<u16> {
    // A label that does not contain its key gets it in brackets, before the dots that promise a
    // dialog and any shortcut, as Windows writes it in Chinese and Japanese.
    let (words, shortcut) = label.split_once('\t').unwrap_or((label, ""));
    let written;
    let label = match access {
        Some(key) if !words.chars().any(|c| key.eq_ignore_ascii_case(&c)) => {
            let stem = words.trim_end_matches(['.', '…']);
            let dots = &words[stem.len()..];
            let tab = if shortcut.is_empty() { "" } else { "\t" };
            written = format!("{stem}({}){dots}{tab}{shortcut}", key.to_ascii_uppercase());
            &written
        }
        _ => label,
    };
    let mut text = String::with_capacity(label.len() + 1);
    for c in label.chars() {
        // Only a key chosen by the menu is an access key. An ampersand
        // in a property label or file name always represents itself.
        if c == '&' {
            text.push('&');
        } else if access.is_some_and(|key| key.eq_ignore_ascii_case(&c)) {
            text.push('&');
            access = None;
        }
        text.push(c);
    }
    text.encode_utf16().chain([0]).collect()
}

pub(super) struct Popup(pub HMENU);
impl Drop for Popup {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.0);
        }
    }
}
impl Popup {
    pub fn new() -> Result<Self, String> {
        unsafe { CreatePopupMenu() }
            .map(Self)
            .map_err(|e| e.to_string())
    }
    pub fn len(&self) -> u32 {
        unsafe { GetMenuItemCount(Some(self.0)) }.max(0) as u32
    }
    fn separator(&self, index: u32) -> bool {
        // GetMenuState will not do: it answers with how many rows a submenu has in the same bits,
        // and one of eight would look like a separator.
        let mut info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE,
            ..Default::default()
        };
        unsafe { GetMenuItemInfoW(self.0, index, true, &mut info) }.is_ok()
            && info.fType.contains(MFT_SEPARATOR)
    }
    /// Folders and their extensions each set their rows apart, and can leave a separator at an
    /// end or two together. Explorer shows one, and only between rows.
    pub fn tidy(&self) {
        let mut previous = true;
        let mut index = 0;
        while index < self.len() {
            let separator = self.separator(index);
            if separator && previous {
                self.remove(index);
                continue;
            }
            previous = separator;
            index += 1;
        }
        if index > 0 && previous {
            self.remove(index - 1);
        }
    }
    /// Takes out the row of that name, whatever its access key is.
    pub fn leave_out(&self, label: &str) {
        let plain = |text: &str| text.replace('&', "");
        let named = |index: &u32| {
            let mut text = [0; 256];
            let length = unsafe { GetMenuStringW(self.0, *index, Some(&mut text), MF_BYPOSITION) };
            let length = usize::try_from(length).unwrap_or_default();
            plain(&String::from_utf16_lossy(&text[..length])) == plain(label)
        };
        if let Some(index) = (0..self.len()).find(named) {
            self.remove(index);
        }
    }
    fn remove(&self, index: u32) {
        let _ = unsafe { DeleteMenu(self.0, index, MF_BYPOSITION) };
    }
    fn insert(&self, position: u32, row: &Row) -> Result<(), String> {
        let mut info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE,
            ..Default::default()
        };
        let mut submenu = None;
        let mut access = None;
        let label = match row {
            Row::Separator => {
                info.fType = MFT_SEPARATOR;
                None
            }
            Row::Action {
                label,
                index,
                mark,
                enabled,
                key,
            } => {
                access = *key;
                info.fMask |= MIIM_ID | MIIM_STATE;
                info.wID = host_id(*index)?;
                info.fState = if *enabled { MFS_ENABLED } else { MFS_DISABLED };
                if *mark == Mark::Radio {
                    info.fType = MFT_RADIOCHECK;
                }
                if *mark != Mark::None {
                    info.fState |= MFS_CHECKED;
                }
                Some(label)
            }
            Row::Branch { label, key, rows } => {
                access = *key;
                if rows.is_empty() {
                    info.fMask |= MIIM_STATE;
                    info.fState = MFS_DISABLED;
                }
                let popup = Self::new()?;
                for child in rows {
                    popup.insert(popup.len(), child)?;
                }
                info.fMask |= MIIM_SUBMENU;
                info.hSubMenu = popup.0;
                submenu = Some(popup);
                Some(label)
            }
        };
        let mut text;
        if let Some(label) = label {
            text = caption(label, access);
            info.fMask |= MIIM_STRING;
            info.dwTypeData = PWSTR(text.as_mut_ptr());
        }
        unsafe { InsertMenuItemW(self.0, position, true, &info) }.map_err(|e| e.to_string())?;
        // The parent owns its submenus only after successful insertion.
        if let Some(submenu) = submenu {
            std::mem::forget(submenu);
        }
        Ok(())
    }
    pub fn compose(
        &self,
        model: &Model,
        context: Option<&IContextMenu>,
        items: bool,
    ) -> Result<(), String> {
        if model.rows.is_empty() {
            return Ok(());
        }
        let mut start = 0;
        let mut existing = Vec::new();
        if items && let Some(context) = context {
            for index in 0..self.len() {
                let id = unsafe { GetMenuItemID(self.0, index as i32) };
                if !(FIRST_COMMAND..=LAST_COMMAND).contains(&id) {
                    continue;
                }
                let Some(name) =
                    crate::shell::items::command_name(context, (id - FIRST_COMMAND) as usize)
                else {
                    continue;
                };
                if name.eq_ignore_ascii_case("open") {
                    start = index + 1;
                }
                if let Some(slot) = model.lookup(&name) {
                    existing.push(slot);
                }
            }
        }
        for row in model.rows.iter().rev() {
            if matches!(row,Row::Action{index,..} if existing.contains(index)) {
                continue;
            }
            self.insert(start, row)?;
        }
        if !items && !model.joined {
            let split = model.rows.len() as u32;
            if self.len() > split && !self.separator(split) {
                self.insert(split, &Row::Separator)?;
            }
        }
        Ok(())
    }
}

fn host_id(index: usize) -> Result<u32, String> {
    if index >= (u16::MAX as u32 - HOST) as usize {
        return Err(windows_error(
            ERROR_CAN_NOT_COMPLETE,
            "Too many menu commands",
        ));
    }
    Ok(HOST + index as u32)
}

impl Model {
    pub(super) fn lookup(&self, name: &str) -> Option<usize> {
        self.aliases
            .iter()
            .find(|(alias, _)| name.eq_ignore_ascii_case(alias))
            .map(|(_, slot)| *slot)
    }
    pub(super) fn selection(&self, context: Option<&IContextMenu>, choice: u32) -> Option<usize> {
        if choice >= HOST && choice < u16::MAX as u32 {
            return Some((choice - HOST) as usize);
        }
        if self.aliases.is_empty() || !(FIRST_COMMAND..=LAST_COMMAND).contains(&choice) {
            return None;
        }
        let command =
            crate::shell::items::command_name(context?, (choice - FIRST_COMMAND) as usize)?;
        self.lookup(&command)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetMenuState, GetSubMenu, MF_CHECKED, MF_DISABLED,
    };
    #[test]
    fn only_explicit_access_keys_are_interpreted() {
        let caption = |s: &str, key| String::from_utf16(&caption(s, key)).unwrap();
        assert_eq!(
            caption("Size All Columns", Some('a')),
            "Size &All Columns\0"
        );
        assert_eq!(caption("Bob & Ann", None), "Bob && Ann\0");
        assert_eq!(caption("排序方式", Some('o')), "排序方式(&O)\0");
        assert_eq!(
            caption("自定义文件夹...", Some('f')),
            "自定义文件夹(&F)...\0"
        );
        assert_eq!(caption("撤消\tCtrl+Z", Some('u')), "撤消(&U)\tCtrl+Z\0");
    }
    #[test]
    fn separators_only_stand_between_rows() {
        let action = |index| Row::Action {
            label: "Row".into(),
            index,
            mark: Mark::None,
            enabled: true,
            key: None,
        };
        let menu = Popup::new().unwrap();
        let rows = [
            Row::Separator,
            action(0),
            Row::Separator,
            Row::Separator,
            action(1),
            action(2),
            Row::Separator,
        ];
        for (index, row) in rows.iter().enumerate() {
            menu.insert(index as u32, row).unwrap();
        }
        menu.tidy();
        let kinds: Vec<_> = (0..menu.len()).map(|i| menu.separator(i)).collect();
        assert_eq!(kinds, [false, true, false, false]);
        // A row whose own rows are eight to fifteen is still a row.
        let views = Popup::new().unwrap();
        let branch = Row::Branch {
            label: "View".into(),
            key: Some('V'),
            rows: (0..10).map(action).collect(),
        };
        views.insert(0, &branch).unwrap();
        views.insert(1, &Row::Separator).unwrap();
        views.tidy();
        assert_eq!(views.len(), 1);
        views.leave_out("Pictures");
        assert_eq!(views.len(), 1);
        views.leave_out("Vie&w");
        assert_eq!(views.len(), 0);
        let bare = Popup::new().unwrap();
        bare.insert(0, &Row::Separator).unwrap();
        bare.tidy();
        assert_eq!(bare.len(), 0);
    }
    #[test]
    fn view_commands_are_distinct_from_provider_ids_and_keep_checked_state() {
        let model = Model {
            needless: None,
            rows: vec![
                Row::Branch {
                    label: "View".into(),
                    key: Some('v'),
                    rows: vec![
                        Row::Action {
                            label: "Details".into(),
                            index: 0,
                            mark: Mark::Radio,
                            key: None,
                            enabled: true,
                        },
                        Row::Action {
                            label: "List".into(),
                            index: 1,
                            mark: Mark::None,
                            key: None,
                            enabled: false,
                        },
                    ],
                },
                Row::Separator,
                Row::Action {
                    label: "Refresh".into(),
                    index: 2,
                    mark: Mark::None,
                    key: None,
                    enabled: true,
                },
            ],
            aliases: vec![("open", 1)],
            joined: false,
            linked: None,
        };
        let menu = Popup::new().unwrap();
        menu.compose(&model, None, false).unwrap();
        assert_eq!(menu.len(), 3);
        assert!(menu.separator(1));
        assert_eq!(model.lookup("Open"), Some(1));
        assert_eq!(model.selection(None, 0), None);
        assert_eq!(model.selection(None, LAST_COMMAND), None);
        assert!(host_id(u16::MAX as usize).is_err());
        unsafe {
            let view = GetSubMenu(menu.0, 0);
            assert_ne!(GetMenuState(view, 0, MF_BYPOSITION) & MF_CHECKED.0, 0);
            assert_ne!(GetMenuState(view, 1, MF_BYPOSITION) & MF_DISABLED.0, 0);
            assert_eq!(model.selection(None, GetMenuItemID(view, 0)), Some(0));
            assert_eq!(model.selection(None, GetMenuItemID(menu.0, 2)), Some(2));
        }
    }
}
