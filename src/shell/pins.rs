//! The order of the folders pinned to Quick access. The Shell's own verb only pins at the end, so
//! a folder dropped between two pins goes through the list Windows keeps them in.
use super::{Apartment, failed, items};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use windows::{
    Win32::{
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::Shell::{
            IShellItem, SHCNE_UPDATEDIR, SHCNF_IDLIST, SHChangeNotify, SHCreateItemFromIDList,
        },
    },
    core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PCWSTR, w},
};

/// A place among the pins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Gap {
    After(Arc<Path>),
    Last,
}

const LIST: GUID = GUID::from_u128(0xf0ae1542_f497_484b_a175_a20db09144ba);
const EXPLORER: PCWSTR = w!("Microsoft.Windows.Explorer");
/// Puts a new pin after the others.
const LAST: i32 = -1;

#[windows::core::interface("e9c5ef8d-fd41-4f72-ba87-eb03bad5817c")]
unsafe trait IAutomaticDestinationList: IUnknown {
    fn initialize(&self, application: PCWSTR, link: PCWSTR, reserved: PCWSTR) -> HRESULT;
    fn has_list(&self, has: *mut i32) -> HRESULT;
    fn get_list(
        &self,
        kind: i32,
        most: u32,
        flags: u32,
        id: *const GUID,
        list: *mut *mut core::ffi::c_void,
    ) -> HRESULT;
    fn add_usage_point(&self, item: *mut core::ffi::c_void) -> HRESULT;
    /// Pins an item in front of the pin with this number, or moves its pin there.
    fn pin_item(&self, item: *mut core::ffi::c_void, before: i32) -> HRESULT;
    fn get_pin_index(&self, item: *mut core::ffi::c_void, index: *mut i32) -> HRESULT;
}

struct Pins(IAutomaticDestinationList);

impl Pins {
    fn open(application: PCWSTR) -> windows::core::Result<Self> {
        let list: IAutomaticDestinationList =
            unsafe { CoCreateInstance(&LIST, None, CLSCTX_INPROC_SERVER) }?;
        unsafe { list.initialize(application, PCWSTR::null(), PCWSTR::null()) }.ok()?;
        Ok(Self(list))
    }

    fn index(&self, item: &IShellItem) -> Option<i32> {
        let mut index = 0;
        unsafe { self.0.get_pin_index(item.as_raw(), &mut index) }
            .is_ok()
            .then_some(index)
    }

    /// Pins the items one after another. A pin that is gone by now leaves them at the end.
    fn place(&self, items: &[IShellItem], after: Option<&IShellItem>) -> windows::core::Result<()> {
        let next = |item: &IShellItem| self.index(item).map_or(LAST, |index| index + 1);
        let mut before = after.map_or(LAST, next);
        for item in items {
            // At the end, only what is not pinned yet is new.
            if before != LAST || self.index(item).is_none() {
                unsafe { self.0.pin_item(item.as_raw(), before) }.ok()?;
            }
            before = next(item);
        }
        Ok(())
    }
}

fn item(path: &Path) -> Result<IShellItem, String> {
    let id = items::parse(path)?;
    unsafe { SHCreateItemFromIDList(id.0) }.map_err(|error| error.to_string())
}

pub(crate) fn place(folders: &[PathBuf], gap: &Gap) -> Result<(), String> {
    let _apartment = Apartment::ole()?;
    let folders = folders
        .iter()
        .map(|path| item(path))
        .collect::<Result<Vec<_>, _>>()?;
    let after = match gap {
        Gap::After(path) => Some(item(path)?),
        Gap::Last => None,
    };
    Pins::open(EXPLORER)
        .and_then(|pins| pins.place(&folders, after.as_ref()))
        .map_err(|error| failed("Could not pin the folder", error))?;
    if let Ok(root) = items::parse(Path::new(crate::listing::HOME_PLACE)) {
        unsafe { SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_IDLIST, Some(root.0.cast()), None) };
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On a list of the test's own, never the one of Quick access.
    #[test]
    fn folders_are_pinned_between_the_two_they_were_dropped_between() {
        let _apartment = Apartment::ole().unwrap();
        let root = std::env::temp_dir().join(format!("rsexplorer-pins-{}", std::process::id()));
        let names = ["a", "b", "c", "d", "e"];
        let items = names.map(|name| {
            std::fs::create_dir_all(root.join(name)).unwrap();
            item(&root.join(name)).unwrap()
        });
        let [a, b, c, d, e] = &items;
        let pins = Pins::open(w!("RSExplorer.Tests.Pins")).unwrap();
        let order = || {
            let mut found: Vec<_> = items
                .iter()
                .zip(names)
                .filter_map(|(item, name)| Some((pins.index(item)?, name)))
                .collect();
            found.sort();
            found.into_iter().map(|(_, name)| name).collect::<String>()
        };
        let clear = || {
            for item in &items {
                let _ = unsafe { pins.0.pin_item(item.as_raw(), -2) };
            }
        };
        clear();
        for item in [a, b, c] {
            unsafe { pins.0.pin_item(item.as_raw(), LAST) }.unwrap();
        }
        assert_eq!(order(), "abc");
        let place = |items: &[&IShellItem], after| {
            let items: Vec<_> = items.iter().map(|&item| item.clone()).collect();
            pins.place(&items, after).unwrap();
        };
        place(&[d, e], Some(a));
        assert_eq!(order(), "adebc");
        // One that is pinned already moves.
        place(&[a], Some(c));
        assert_eq!(order(), "debca");
        place(&[c], Some(e));
        assert_eq!(order(), "decba");
        place(&[d], None);
        assert_eq!(order(), "decba");
        clear();
        let _ = std::fs::remove_dir_all(root);
    }
}
