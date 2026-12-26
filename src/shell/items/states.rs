//! Only ask for Start, image and cloud verbs when relevant. Loading
//! the complete classic menu here runs every installed Shell extension,
//! including handlers for actions the user never sees.
use super::{Commands, Verb, array};
use std::path::PathBuf;
use windows::{
    Win32::{
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IDataObject},
        UI::Shell::{
            BHID_DataObject, ECS_DISABLED, ECS_HIDDEN, IContextMenu, IExplorerCommandState,
            IShellExtInit, IShellItemArray,
        },
    },
    core::{GUID, Interface},
};
use winreg::{RegKey, enums::HKEY_CLASSES_ROOT};

const START: GUID = GUID::from_u128(0x470c0ebd_5d73_4d58_9ced_e91e22e23282);
const AVAILABILITY: [(&str, GUID); 2] = [
    (
        "MakeAvailableOffline",
        GUID::from_u128(0x51cafef2_c040_4022_a152_53033ee9a02b),
    ),
    (
        "MakeAvailableOnline",
        GUID::from_u128(0x96ac7453_0b2a_451e_9a1a_203ca034af96),
    ),
];

/// Only use the known Windows implementations when registered for these
/// verbs. A different registration goes through the Shell's regular menu.
fn registered(key: &str, value: &str, class: GUID) -> Option<()> {
    let entry = RegKey::predef(HKEY_CLASSES_ROOT).open_subkey(key).ok()?;
    let id: String = entry.get_value(value).ok()?;
    (GUID::try_from(id.trim_matches(['{', '}'])).ok()? == class).then_some(())
}

/// Supply the actual file association to the image handler, but limit the
/// menu to this extension's system key. The bare handler can acknowledge
/// command IDs without exposing either rotation in its enabled menu.
pub(crate) fn picture_commands(path: &std::path::Path) -> Option<(bool, bool)> {
    use std::mem::ManuallyDrop;
    use windows::Win32::{
        System::Registry::HKEY,
        UI::Shell::{
            BHID_AssociationArray, DEFCONTEXTMENU, IQueryAssociations, IShellFolder, IShellItem,
            SHBindToParent, SHCreateDefaultContextMenu, SHCreateItemFromIDList,
        },
    };
    let suffix = path.extension()?.to_ascii_lowercase();
    if !super::super::content::picture_type(&suffix) {
        return None;
    }
    let ext = suffix.to_str()?;
    let association = RegKey::predef(HKEY_CLASSES_ROOT)
        .open_subkey(format!(r"SystemFileAssociations\.{ext}"))
        .ok()?;
    let key = HKEY(association.raw_handle());
    let id = super::parse(path).ok()?;
    let mut child = std::ptr::null_mut();
    let folder: IShellFolder = unsafe { SHBindToParent(id.0, Some(&mut child)) }.ok()?;
    if child.is_null() {
        return None;
    }
    let item: IShellItem = unsafe { SHCreateItemFromIDList(id.0) }.ok()?;
    let info: IQueryAssociations =
        unsafe { item.BindToHandler(None, &BHID_AssociationArray) }.ok()?;
    let mut descriptor = DEFCONTEXTMENU {
        punkAssociationInfo: ManuallyDrop::new(Some(info.cast().ok()?)),
        psf: ManuallyDrop::new(Some(folder)),
        cidl: 1,
        apidl: &mut child,
        cKeys: 1,
        aKeys: &key,
        ..Default::default()
    };
    // The descriptor borrows both interfaces for this call. Release both
    // owned references before propagating a failure.
    let handler = unsafe {
        let result = SHCreateDefaultContextMenu::<IContextMenu>(&descriptor);
        ManuallyDrop::drop(&mut descriptor.psf);
        ManuallyDrop::drop(&mut descriptor.punkAssociationInfo);
        result.ok()?
    };
    let menu = Commands::load(handler).ok()?;
    let mut wallpaper = false;
    let mut right = false;
    let mut left = false;
    for (_, name) in menu.verbs() {
        wallpaper |= name.eq_ignore_ascii_case("setdesktopwallpaper");
        right |= name.eq_ignore_ascii_case("rotate90");
        left |= name.eq_ignore_ascii_case("rotate270");
    }
    Some((wallpaper, right && left))
}

pub(super) fn is_start(id: &str) -> bool {
    GUID::try_from(id.trim_matches(['{', '}'])).is_ok_and(|id| id == START)
}

pub(super) fn start(selection: &IShellItemArray, verbs: &mut Vec<Verb>) -> Option<()> {
    registered(
        r"Folder\shellex\ContextMenuHandlers\PintoStartScreen",
        "",
        START,
    )?;
    let handler: IContextMenu =
        unsafe { CoCreateInstance(&START, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let init: IShellExtInit = handler.cast().ok()?;
    let data: IDataObject = unsafe { selection.BindToHandler(None, &BHID_DataObject) }.ok()?;
    unsafe { init.Initialize(None, &data, None) }.ok()?;
    let menu = Commands::load(handler).ok()?;
    verbs.extend(menu.rows_in(menu.popup).map(|(_, verb)| verb));
    Some(())
}

fn availability(name: &str, state: u32) -> Option<Verb> {
    (state & ECS_HIDDEN.0 as u32 == 0).then(|| Verb {
        name: name.to_owned(),
        enabled: state & ECS_DISABLED.0 as u32 == 0,
    })
}

pub(super) fn selection(paths: &[PathBuf], folder: bool) -> Option<Vec<Verb>> {
    let items = array(paths).ok()?;
    let mut verbs = Vec::with_capacity(3);
    if folder && paths.len() == 1 {
        start(&items, &mut verbs)?;
    }
    for (name, class) in AVAILABILITY {
        registered(
            &format!(r"AllSyncRootObjects\shell\{name}"),
            "CommandStateHandler",
            class,
        )?;
        let command: IExplorerCommandState =
            unsafe { CoCreateInstance(&class, None, CLSCTX_INPROC_SERVER) }.ok()?;
        let state = unsafe { command.GetState(&items, true) }.ok()?;
        verbs.extend(availability(name, state));
    }
    Some(verbs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_cloud_actions_remain_visible_and_hidden_ones_do_not() {
        use windows::Win32::UI::Shell::{ECS_CHECKBOX, ECS_CHECKED};
        for flags in [0, ECS_CHECKBOX.0, ECS_CHECKBOX.0 | ECS_CHECKED.0] {
            assert!(availability("Keep", flags as u32).unwrap().enabled);
            assert!(
                !availability("Free", (flags | ECS_DISABLED.0) as u32)
                    .unwrap()
                    .enabled
            );
            assert!(availability("Hidden", (flags | ECS_HIDDEN.0) as u32).is_none());
        }
    }

    #[test]
    #[ignore = "compares Windows command states with the real folder menu without invoking any command"]
    fn selection_matches_windows_menu() {
        let _apt = crate::shell::Apartment::ole().unwrap();
        let mut targets = vec![std::env::current_dir().unwrap()];
        if let Some(dir) = std::env::var_os("RSEXPLORER_TEST_CLOUD_FOLDER") {
            let folder = PathBuf::from(dir).join("Trial folder");
            assert!(folder.is_dir(), "missing online-only test folder");
            targets.push(folder);
        }
        for path in targets {
            let paths = [path];
            let actual = selection(&paths, true).expect("registered Windows state providers");
            let menu = super::super::context(&paths)
                .and_then(Commands::load)
                .unwrap();
            let expected: Vec<_> = menu.rows_in(menu.popup).map(|(_, verb)| verb).collect();
            let state = |rows: &[Verb], name: &str| {
                rows.iter()
                    .find(|r| r.name.eq_ignore_ascii_case(name))
                    .map(|r| r.enabled)
            };
            for name in [
                "PinToStartScreen",
                "UnpinFromStart",
                "MakeAvailableOffline",
                "MakeAvailableOnline",
            ] {
                assert_eq!(state(&actual, name), state(&expected, name), "{name}");
            }
        }
    }
}
