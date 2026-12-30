//! Explorer edits a drive's volume label and the display name of This PC.
//! Neither operation is a file rename. Ask the item's parent for its editable
//! text, leaving the drive letter and the namespace's identity untouched.
use super::{Apartment, items};
use crate::locale::{Text, tr};
use crate::places_tree::THIS_PC_PLACE;
use crate::shell::windows_error;
use std::path::{Component, Path, PathBuf, Prefix};
use windows::Win32::Foundation::{ERROR_FILE_INVALID, ERROR_FILE_NOT_FOUND};
use windows::{
    Win32::{
        Foundation::HWND,
        System::{Com::CoTaskMemFree, SystemServices::SFGAO_CANRENAME},
        UI::{
            Shell::{
                IShellFolder, IShellItem, SHBindToParent, SHCreateItemFromIDList, SHGDN_FOREDITING,
                SHGDN_INFOLDER, SHGDNF, SIGDN_PARENTRELATIVEEDITING,
            },
            WindowsAndMessaging::IsWindow,
        },
    },
    core::HSTRING,
};

#[derive(Clone, Debug)]
pub(crate) struct Label {
    path: PathBuf,
    text: String,
}

pub(crate) fn supports(path: &Path) -> bool {
    if path == Path::new(THIS_PC_PLACE) || crate::listing::on_device(path) {
        return true;
    }
    let mut parts = path.components();
    matches!(parts.next(),Some(Component::Prefix(prefix)) if matches!(prefix.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
        && parts.next() == Some(Component::RootDir)
        && parts.next().is_none()
}

fn editable(id: &items::Pidl) -> Option<String> {
    unsafe {
        let item: IShellItem = SHCreateItemFromIDList(id.0).ok()?;
        if !item
            .GetAttributes(SFGAO_CANRENAME)
            .ok()?
            .contains(SFGAO_CANRENAME)
        {
            return None;
        }
        let raw = item.GetDisplayName(SIGDN_PARENTRELATIVEEDITING).ok()?;
        if raw.is_null() {
            return None;
        }
        let text = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        text
    }
}

impl Label {
    pub(crate) fn read(path: &Path) -> Option<Self> {
        if !supports(path) {
            return None;
        }
        let _apartment = Apartment::initialize().ok()?;
        let pidl = items::parse(path).ok()?;
        Some(Self {
            path: path.to_owned(),
            text: editable(&pidl)?,
        })
    }
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
    pub(crate) fn text(&self) -> &str {
        &self.text
    }
    pub(crate) fn rename(&self, requested: &str, owner: Option<isize>) -> Result<(), String> {
        let owner = owner
            .map(|raw| HWND(raw as *mut _))
            .filter(|w| unsafe { IsWindow(Some(*w)).as_bool() })
            .ok_or_else(String::new)?;
        let _apartment = Apartment::ole()?;
        let pidl = items::parse(&self.path)?;
        if editable(&pidl).as_deref() != Some(self.text.as_str()) {
            return Err(windows_error(
                ERROR_FILE_INVALID,
                "The name or permissions changed. Try editing the item again",
            ));
        }
        if requested.contains('\0') || requested.trim().is_empty() {
            return Err(tr(Text::MustTypeName).into());
        }
        let mut child = std::ptr::null_mut();
        let parent: IShellFolder =
            unsafe { SHBindToParent(pidl.0, Some(&mut child)) }.map_err(|e| e.to_string())?;
        if child.is_null() {
            return Err(windows_error(
                ERROR_FILE_NOT_FOUND,
                "The Shell could not identify the item",
            ));
        }
        unsafe {
            parent.SetNameOf(
                Some(owner),
                child,
                &HSTRING::from(requested),
                SHGDNF(SHGDN_FOREDITING.0 | SHGDN_INFOLDER.0),
                None,
            )
        }
        .map_err(|e| e.to_string())
    }
}

/// The namespace's Delete action belongs to the desktop icon. This request
/// cannot be redirected to a disk, a folder, or the contents of This PC.
pub(crate) fn remove_pc_icon(owner: Option<HWND>) -> Result<(), String> {
    let _apartment = Apartment::ole()?;
    if !super::confirm::remove_pc_icon(owner) {
        return Err(String::new());
    }
    items::invoke(&[THIS_PC_PLACE.into()], "delete", owner)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_known_root_objects_use_shell_label_edits() {
        let phone = r"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\\\?\usb#phone";
        for path in [THIS_PC_PLACE, r"C:\", r"\\?\D:\", phone] {
            assert!(supports(Path::new(path)));
        }
        for path in [
            r"C:",
            r"C:\Documents",
            r"\\host\dir",
            "::Home",
            "::Network",
            r"\",
        ] {
            assert!(!supports(Path::new(path)));
        }
    }
    #[test]
    #[ignore = "reads the editable name of This PC and the test volume"]
    fn read_only_edit_labels() {
        let pc = Label::read(Path::new(THIS_PC_PLACE)).unwrap();
        assert!(!pc.text().is_empty());
        let cwd = std::env::current_dir().unwrap();
        let root = cwd.ancestors().last().unwrap();
        assert!(Label::read(&cwd).is_none());
        if let Some(drive) = Label::read(root) {
            assert_eq!(drive.path(), root);
            assert!(!drive.text().contains('\\'));
        }
    }
}
