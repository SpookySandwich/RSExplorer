//! Walk the Windows Shell on one STA. Child pointers are relative to the bound
//! parent, and owned PIDLs stay alive through GetUIObjectOf when needed.
use super::{items::Pidl, rights::Rights};
use crate::locale::{Text, tr};
use std::{
    ffi::{OsStr, OsString},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    time::{Duration, SystemTime},
};
use windows::{
    Win32::{
        Foundation::{FILETIME, HWND, LPARAM},
        System::{
            Com::CoTaskMemFree,
            SystemServices::{SFGAO_FLAGS, SFGAO_FOLDER, SFGAO_SHARE},
        },
        UI::Shell::{
            Common::{ITEMIDLIST, STRRET},
            IEnumIDList, IShellFolder, IShellItem, IShellItem2, IShellLibrary, SHCONTF_FOLDERS,
            SHCONTF_NONFOLDERS, SHCreateItemWithParent, SHGDN_FORPARSING, SHGDN_INFOLDER, SHGDNF,
            SHGetDesktopFolder, SHParseDisplayName, StrRetToStrW,
        },
    },
    core::{PCWSTR, PWSTR},
};

/// Has Windows ask whether to take the right to read a folder that is closed to this user. Its
/// Shell asks by itself when it is given a window, and changes the folder's permissions if the
/// answer is Continue. True if the folder can be read now, and None if nothing was asked.
pub(crate) fn ask_for_access(owner: isize, path: &std::path::Path) -> Option<bool> {
    use windows::Win32::UI::WindowsAndMessaging::IsWindow;
    let owner = HWND(owner as *mut _);
    if !unsafe { IsWindow(Some(owner)).as_bool() } {
        return None;
    }
    let _apartment = super::Apartment::ole().ok()?;
    let folder = bind(path.as_os_str(), "a closed folder").ok()?;
    let flags = SHCONTF_FOLDERS.0 | SHCONTF_NONFOLDERS.0;
    let mut items = None;
    Some(unsafe { folder.EnumObjects(owner, flags as u32, &mut items) }.is_ok())
}

pub(crate) struct Child<'a> {
    pub folder: &'a IShellFolder,
    pub pidl: *const ITEMIDLIST,
}

impl Child<'_> {
    fn display_name(&self, flags: SHGDNF) -> Option<OsString> {
        let mut value = STRRET::default();
        unsafe { self.folder.GetDisplayNameOf(self.pidl, flags, &mut value) }.ok()?;
        let mut text = PWSTR::null();
        let result = unsafe { StrRetToStrW(&mut value, Some(self.pidl), &mut text) };
        let name = (result.is_ok() && !text.is_null())
            .then(|| OsString::from_wide(unsafe { text.as_wide() }));
        unsafe { CoTaskMemFree(Some(text.0.cast())) };
        name.filter(|name| !name.is_empty())
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.display_name(SHGDN_FORPARSING).map(PathBuf::from)
    }

    pub fn name(&self) -> Option<String> {
        self.display_name(SHGDN_INFOLDER)
            .map(|s| s.to_string_lossy().into_owned())
    }

    pub(crate) fn relative_name(&self) -> Option<OsString> {
        self.display_name(SHGDNF(SHGDN_FORPARSING.0 | SHGDN_INFOLDER.0))
    }

    pub fn item(&self) -> Option<IShellItem2> {
        unsafe { SHCreateItemWithParent(None, self.folder, self.pidl) }.ok()
    }

    /// What Explorer's Type column says of it. Empty for some things that are not files.
    pub fn type_name(&self) -> Option<String> {
        use windows::{Win32::Foundation::PROPERTYKEY, core::GUID};
        const ITEM_TYPE_TEXT: PROPERTYKEY = PROPERTYKEY {
            fmtid: GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac),
            pid: 4,
        };
        let text = unsafe { self.item()?.GetString(&ITEM_TYPE_TEXT) }.ok()?;
        let name = unsafe { text.to_string() }.ok();
        unsafe { CoTaskMemFree(Some(text.0.cast())) };
        name
    }

    pub fn rights(&self) -> Rights {
        let mut flags = Rights::ASKED.0;
        unsafe { self.folder.GetAttributesOf(&[self.pidl], &mut flags) }
            .map(|()| Rights::new(SFGAO_FLAGS(flags)))
            .unwrap_or_default()
    }

    pub fn folder_and_shared(&self) -> Option<(bool, bool)> {
        let mut flags = SFGAO_FOLDER.0 | SFGAO_SHARE.0;
        unsafe { self.folder.GetAttributesOf(&[self.pidl], &mut flags) }.ok()?;
        Some((flags & SFGAO_FOLDER.0 != 0, flags & SFGAO_SHARE.0 != 0))
    }
}

/// One thing on the Shell's desktop.
pub(crate) struct DesktopItem {
    pub name: String,
    pub path: PathBuf,
    pub rights: Rights,
}

/// Some virtual folders (notably Home) suppress files unless both flags are requested.
pub(crate) fn walk(
    path: &str,
    title: &str,
    mut visit: impl FnMut(&Child<'_>) -> bool,
) -> Result<(), String> {
    enumerate(
        path.as_ref(),
        title,
        SHCONTF_FOLDERS.0 | SHCONTF_NONFOLDERS.0,
        |folder, entry| {
            visit(&Child {
                folder,
                pidl: entry.0,
            })
        },
    )
}

pub(crate) fn enumerate(
    path: &OsStr,
    title: &str,
    flags: i32,
    visit: impl FnMut(&IShellFolder, Pidl) -> bool,
) -> Result<(), String> {
    let _apartment = crate::shell::Apartment::ole()?;
    // The modern Home registration and its Quick access predecessor
    // can have different sets of documents. Use the same parent for
    // enumerating and for subsequent Shell commands.
    let folder = bind(path, title).or_else(|error| {
        if path == OsStr::new(super::home::HOME) {
            bind(OsStr::new(super::home::QUICK_ACCESS), title)
        } else {
            Err(error)
        }
    })?;
    enumerate_children(&folder, title, flags, visit)
}

pub(crate) fn bind(path: &OsStr, title: &str) -> Result<IShellFolder, String> {
    let mut raw = std::ptr::null_mut();
    let name: Vec<u16> = path.encode_wide().chain([0]).collect();
    let result = unsafe { SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut raw, 0, None) };
    let root = Pidl(raw);
    result.map_err(|error| crate::shell::failed(&format!("Could not open: {title}"), error))?;
    let desktop = unsafe { SHGetDesktopFolder() }
        .map_err(|error| crate::shell::failed("Could not open the Windows Shell desktop", error))?;
    unsafe { desktop.BindToObject::<_, IShellFolder>(root.0, None) }
        .map_err(|error| crate::shell::failed(&format!("Could not open: {title}"), error))
}

/// The Shell desktop is the root of the address trail. It includes known
/// folders, namespace objects, and browsable items on both desktops.
/// Keep the parent and every relative PIDL on this thread until sorted.
pub(crate) fn desktop_items(
    flags: i32,
    cancel: &std::sync::atomic::AtomicBool,
    wanted: impl Fn(&Child<'_>) -> bool,
) -> Result<Vec<DesktopItem>, String> {
    use std::sync::atomic::Ordering::Relaxed;
    let _apartment = crate::shell::Apartment::ole()?;
    let desktop = unsafe { SHGetDesktopFolder() }.map_err(|e| e.to_string())?;
    let mut ids = Vec::new();
    enumerate_children(&desktop, tr(Text::Desktop), flags, |folder, id| {
        if wanted(&Child { folder, pidl: id.0 }) {
            ids.push(id);
        }
        !cancel.load(Relaxed)
    })?;
    if cancel.load(Relaxed) {
        return Ok(Vec::new());
    }
    ids.sort_by(|a, b| {
        // CompareIDs encodes a signed comparison in the low word of a
        // successful HRESULT. Preserve enumeration order on a failure.
        let result = unsafe { desktop.CompareIDs(LPARAM(0), a.0, b.0) };
        if result.is_err() {
            std::cmp::Ordering::Equal
        } else {
            (result.0 as i16).cmp(&0)
        }
    });
    Ok(ids
        .into_iter()
        .take_while(|_| !cancel.load(Relaxed))
        .filter_map(|id| {
            let child = Child {
                folder: &desktop,
                pidl: id.0,
            };
            let mut path = child.path()?;
            if !path.is_absolute()
                && let Some(file) = child.item().and_then(|item| filesystem_path(&item))
            {
                path = file;
            }
            Some(DesktopItem {
                name: child.name()?,
                path,
                rights: child.rights(),
            })
        })
        .collect())
}

pub(crate) fn enumerate_children(
    folder: &IShellFolder,
    title: &str,
    flags: i32,
    mut visit: impl FnMut(&IShellFolder, Pidl) -> bool,
) -> Result<(), String> {
    let mut enumeration: Option<IEnumIDList> = None;
    unsafe { folder.EnumObjects(HWND::default(), flags as u32, &mut enumeration) }
        .ok()
        .map_err(|error| crate::shell::failed(&format!("Could not read: {title}"), error))?;
    let Some(children) = enumeration else {
        return Ok(());
    };
    loop {
        let mut raw = [std::ptr::null_mut()];
        let mut count = 0;
        let status = unsafe { children.Next(&mut raw, Some(&mut count)) };
        let entry = Pidl(raw[0]);
        status
            .ok()
            .map_err(|error| crate::shell::failed(&format!("Could not read: {title}"), error))?;
        if count == 0 {
            break;
        }
        if !entry.0.is_null() && !visit(folder, entry) {
            return Ok(());
        }
    }
    Ok(())
}

/// The Shell owns the item and the caller owns the name. Some virtual items
/// have a parsing name but no corresponding file on disk.
pub(crate) fn filesystem_path(item: &IShellItem) -> Option<PathBuf> {
    let value =
        unsafe { item.GetDisplayName(windows::Win32::UI::Shell::SIGDN_FILESYSPATH) }.ok()?;
    if value.is_null() {
        return None;
    }
    let path = PathBuf::from(OsString::from_wide(unsafe { value.as_wide() }));
    unsafe { CoTaskMemFree(Some(value.0.cast())) };
    path.is_absolute().then_some(path)
}

/// Read the contributing directories for a Shell library once per refresh.
/// The file view and gallery then use the fast directory/index paths.
pub(crate) fn library_roots(library: &IShellLibrary) -> windows::core::Result<Vec<PathBuf>> {
    use windows::Win32::UI::Shell::{IShellItemArray, LFF_FORCEFILESYSTEM};
    let folders: IShellItemArray = unsafe { library.GetFolders(LFF_FORCEFILESYSTEM) }?;
    let mut roots = Vec::new();
    for index in 0..unsafe { folders.GetCount() }? {
        let Ok(item) = (unsafe { folders.GetItemAt(index) }) else {
            continue;
        };
        if let Some(path) = filesystem_path(&item)
            && !roots.contains(&path)
        {
            roots.push(path);
        }
    }
    Ok(roots)
}

pub(crate) fn library_destination(library: &IShellLibrary) -> Option<PathBuf> {
    use windows::Win32::UI::Shell::DSFT_DETECT;
    // An owner and a guest can have different default save locations.
    let item: IShellItem = unsafe { library.GetDefaultSaveFolder(DSFT_DETECT) }.ok()?;
    filesystem_path(&item)
}

pub(crate) fn time(value: FILETIME) -> Option<SystemTime> {
    let ticks = (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime);
    time_from_ticks(ticks)
}

pub(crate) fn time_from_ticks(ticks: u64) -> Option<SystemTime> {
    const UNIX: u64 = 116_444_736_000_000_000;
    if ticks == 0 {
        return None;
    }
    let delta = ticks.abs_diff(UNIX);
    let duration = Duration::new(delta / 10_000_000, ((delta % 10_000_000) * 100) as u32);
    if ticks < UNIX {
        SystemTime::UNIX_EPOCH.checked_sub(duration)
    } else {
        SystemTime::UNIX_EPOCH.checked_add(duration)
    }
}
