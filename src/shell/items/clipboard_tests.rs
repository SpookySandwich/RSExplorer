//! Copy, Cut, Paste and Paste shortcut beside the commands Explorer has for them. This empties and
//! fills the clipboard, so it only runs on a window station without a user, which has its own.
use super::*;
use crate::shell::{Request, execute};
use std::{collections::BTreeMap, fs};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM, POINTL, RECT, WPARAM},
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            DataExchange::{
                CloseClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardFormatNameW,
                GetClipboardSequenceNumber, OpenClipboard,
            },
            Memory::{GlobalLock, GlobalUnlock},
            Ole::{
                DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, IDropTarget,
                OleFlushClipboard, OleGetClipboard,
            },
            StationsAndDesktops::{GetProcessWindowStation, GetUserObjectInformationW, UOI_NAME},
            SystemServices::{MK_CONTROL, MK_LBUTTON, MK_SHIFT, MODIFIERKEYS_FLAGS},
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetFocus, SetKeyboardState, VIRTUAL_KEY, VK_CONTROL, VK_INSERT, VK_SHIFT,
            },
            Shell::{
                BHID_SFObject, ExplorerBrowser, IExplorerBrowser, IFolderView, IInputObject,
                IShellFolder, IShellItem, IShellView, SHCreateItemFromIDList, SVGIO_BACKGROUND,
                SVSI_FOCUSED, SVSI_SELECT,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, MSG, WINDOW_EX_STYLE, WM_KEYDOWN,
                WS_OVERLAPPEDWINDOW, WS_VISIBLE,
            },
        },
    },
    core::{Interface, Result, w},
};

/// The user's clipboard belongs to WinSta0. Never go on there.
fn require_own_clipboard() {
    let mut name = [0u16; 128];
    unsafe {
        GetUserObjectInformationW(
            HANDLE(GetProcessWindowStation().unwrap().0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            size_of_val(&name) as u32,
            None,
        )
    }
    .unwrap();
    let end = name.iter().position(|&unit| unit == 0).unwrap();
    let name = String::from_utf16_lossy(&name[..end]);
    assert!(
        name.starts_with("Service-0x"),
        "this is {name}, whose clipboard is the user's"
    );
}

/// The names of what is on the clipboard, with the number each short one holds.
fn formats() -> Vec<String> {
    let mut found = Vec::new();
    unsafe {
        OpenClipboard(None).unwrap();
        let mut format = 0;
        loop {
            format = EnumClipboardFormats(format);
            if format == 0 {
                break;
            }
            let mut text = [0u16; 128];
            let length = GetClipboardFormatNameW(format, &mut text);
            let name = match length {
                0 => format!("#{format}"),
                length => String::from_utf16_lossy(&text[..length as usize]),
            };
            if name == "Preferred DropEffect"
                && let Ok(data) = GetClipboardData(format)
            {
                let block = windows::Win32::Foundation::HGLOBAL(data.0);
                let effect = *GlobalLock(block).cast::<u32>();
                let _ = GlobalUnlock(block);
                found.push(format!("{name}={effect}"));
            } else if name.starts_with("FileName")
                && let Ok(data) = GetClipboardData(format)
            {
                let block = windows::Win32::Foundation::HGLOBAL(data.0);
                let size = windows::Win32::System::Memory::GlobalSize(block);
                let bytes = std::slice::from_raw_parts(GlobalLock(block).cast::<u8>(), size);
                let text = bytes.iter().filter(|&&byte| byte != 0).copied();
                let text = String::from_utf8_lossy(&text.collect::<Vec<_>>()).into_owned();
                let _ = GlobalUnlock(block);
                found.push(format!("{name}={text} ({size})"));
            } else {
                found.push(name);
            }
        }
        CloseClipboard().unwrap();
    }
    found.sort();
    found
}

fn tree(root: &Path) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            let name = path.strip_prefix(root).unwrap().display().to_string();
            if path.is_dir() {
                found.insert(name, "folder".into());
                folders.push(path);
            } else if path.extension().is_some_and(|ext| ext == "lnk") {
                let target = crate::shell::shortcut::target(&path);
                let target = target.map(|path| path.strip_prefix(root).unwrap().to_owned());
                found.insert(name, format!("leads to {target:?}"));
            } else {
                found.insert(name, fs::read_to_string(&path).unwrap());
            }
        }
    }
    found
}

/// What a folder makes of the clipboard when it is dropped there with these keys held.
fn drop_there(folder: &Path, keys: MODIFIERKEYS_FLAGS) -> Result<DROPEFFECT> {
    let id = parse(folder).unwrap();
    let mut effect = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
    unsafe {
        let item: IShellItem = SHCreateItemFromIDList(id.0)?;
        let folder: IShellFolder = item.BindToHandler(None, &BHID_SFObject)?;
        let target: IDropTarget = folder.CreateViewObject(HWND::default())?;
        let data = OleGetClipboard()?;
        target.DragEnter(&data, keys, POINTL::default(), &mut effect)?;
        target.Drop(&data, keys, POINTL::default(), &mut effect)?;
    }
    Ok(effect)
}

/// Explorer's own list of a folder, in a window of this test.
struct View {
    window: HWND,
    browser: IExplorerBrowser,
}

impl View {
    fn open(folder: &Path) -> Result<Self> {
        let id = parse(folder).unwrap();
        let bounds = RECT {
            right: 800,
            bottom: 600,
            ..RECT::default()
        };
        unsafe {
            let window = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                PCWSTR::null(),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                0,
                0,
                800,
                600,
                None,
                None,
                None,
                None,
            )?;
            let browser: IExplorerBrowser =
                CoCreateInstance(&ExplorerBrowser, None, CLSCTX_INPROC_SERVER)?;
            browser.Initialize(window, &bounds, None)?;
            browser.BrowseToIDList(id.0, 0)?;
            handle_messages(std::time::Duration::from_millis(1200));
            Ok(Self { window, browser })
        }
    }

    /// The Paste rows of the menu on its background, and whether each can be chosen.
    fn rows(&self) -> Result<String> {
        let view: IShellView = unsafe { self.browser.GetCurrentView() }?;
        let menu: IContextMenu = unsafe { view.GetItemObject(SVGIO_BACKGROUND) }?;
        let commands = Commands::load(menu).unwrap();
        let rows = commands.rows_in(commands.popup);
        let rows = rows.filter(|(_, verb)| verb.name.to_ascii_lowercase().contains("paste"));
        let rows = rows.map(|(_, verb)| format!("{} {}", verb.name, verb.enabled));
        Ok(rows.collect::<Vec<_>>().join(", "))
    }
}

impl View {
    /// Presses a key in the list, with the first item selected.
    fn press(&self, held: VIRTUAL_KEY, key: VIRTUAL_KEY) -> Result<()> {
        let input: IInputObject = self.browser.cast()?;
        let view: IFolderView = unsafe { self.browser.GetCurrentView() }?;
        let mut keys = [0u8; 256];
        keys[held.0 as usize] = 0x80;
        unsafe {
            input.UIActivateIO(true, std::ptr::null())?;
            view.SelectItem(0, (SVSI_SELECT.0 | SVSI_FOCUSED.0) as u32)?;
            SetKeyboardState(&keys)?;
            let message = MSG {
                hwnd: GetFocus(),
                message: WM_KEYDOWN,
                wParam: WPARAM(key.0 as usize),
                lParam: LPARAM(1),
                ..MSG::default()
            };
            let taken = input.TranslateAcceleratorIO(&message);
            handle_messages(std::time::Duration::from_millis(1200));
            SetKeyboardState(&[0; 256])?;
            taken
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        let _ = unsafe { self.browser.Destroy() };
        let _ = unsafe { DestroyWindow(self.window) };
    }
}

fn offered(folder: &Path) -> String {
    match View::open(folder).and_then(|view| view.rows()) {
        Ok(rows) => rows,
        Err(error) => format!("no view: {error}"),
    }
}

#[derive(Clone, Copy, Debug)]
enum Side {
    Explorer,
    RSExplorer,
}

impl Side {
    fn put(self, paths: &[PathBuf], cut: bool) {
        match self {
            Self::Explorer => {
                invoke(paths, if cut { "cut" } else { "copy" }, None).unwrap();
                handle_messages(std::time::Duration::from_millis(300));
                // Explorer still has what it cut, and is told when that has been pasted.
                if !cut {
                    unsafe { OleFlushClipboard() }.unwrap();
                }
            }
            Self::RSExplorer if cut => drop(execute(Request::CutToClipboard(paths.into()), None)),
            Self::RSExplorer => drop(execute(Request::CopyToClipboard(paths.into()), None)),
        }
    }

    fn paste(self, folder: &Path, links: bool) {
        let result = match self {
            Self::Explorer => {
                let result = if links {
                    let keys = MK_LBUTTON | MK_CONTROL | MK_SHIFT;
                    drop_there(folder, keys)
                        .map(drop)
                        .map_err(|err| err.to_string())
                } else {
                    invoke(&[folder.into()], "paste", None)
                };
                handle_messages(std::time::Duration::from_millis(1500));
                result
            }
            Self::RSExplorer if links => {
                execute(Request::PasteLinks(folder.into()), None).map(drop)
            }
            Self::RSExplorer => execute(Request::PasteInto(folder.into()), None).map(drop),
        };
        if let Err(error) = result {
            println!("  {self:?} says: {error:?}");
        }
    }
}

#[test]
#[ignore = "needs a window station of its own, for it uses the clipboard"]
fn explorer_offers_to_paste_what_was_copied_here() {
    require_own_clipboard();
    let _apartment = crate::shell::Apartment::ole().unwrap();
    let root = std::env::temp_dir().join(format!("rsexplorer-offers-{}", std::process::id()));
    fs::create_dir_all(root.join("to")).unwrap();
    fs::write(root.join("one.txt"), "1").unwrap();
    for cut in [false, true] {
        for side in [Side::Explorer, Side::RSExplorer] {
            side.put(&[root.join("one.txt")], cut);
            let rows = offered(&root.join("to"));
            println!("{side:?} cut={cut}: {rows} | {:?}", formats());
            println!(
                "   RSExplorer: files {}, shortcuts {:?}",
                crate::shell::clipboard_has_files(),
                crate::shell::clipboard_takes_links()
            );
            let expected = if cut {
                "paste true"
            } else {
                "paste true, pastelink true"
            };
            assert_eq!(rows, expected);
            assert_eq!(crate::shell::clipboard_takes_links(), Some(!cut));
        }
    }
    let many = root.join("many");
    fs::create_dir_all(&many).unwrap();
    let paths: Vec<_> = (0..3000).map(|i| many.join(format!("{i}.txt"))).collect();
    paths.iter().for_each(|path| fs::write(path, "x").unwrap());
    let start = std::time::Instant::now();
    Side::RSExplorer.put(&paths, false);
    println!("3000 files on the clipboard after {:?}", start.elapsed());
    // What one of them copied or cut, the other pastes.
    for (from, to) in [
        (Side::Explorer, Side::RSExplorer),
        (Side::RSExplorer, Side::Explorer),
    ] {
        let root = root.join(format!("{from:?}"));
        fs::create_dir_all(root.join("folder")).unwrap();
        fs::create_dir_all(root.join("to")).unwrap();
        for name in ["one.txt", "two.txt", r"folder\inner.txt"] {
            fs::write(root.join(name), name).unwrap();
        }
        from.put(&[root.join("one.txt"), root.join("folder")], false);
        to.paste(&root.join("to"), false);
        to.paste(&root.join("to"), true);
        from.put(&[root.join("two.txt")], true);
        to.paste(&root.join("to"), false);
        let found = tree(&root).into_keys().collect::<Vec<_>>();
        println!(
            "{from:?} to {to:?}: {found:?}, then on the clipboard: {:?}",
            formats()
        );
        assert_eq!(
            found,
            [
                "folder",
                r"folder\inner.txt",
                "one.txt",
                "to",
                r"to\folder",
                r"to\folder - Shortcut.lnk",
                r"to\folder\inner.txt",
                r"to\one.txt",
                r"to\one.txt - Shortcut.lnk",
                r"to\two.txt",
            ]
        );
    }
    let _ = fs::remove_dir_all(root);
}

#[test]
#[ignore = "needs a window station of its own, for it uses the clipboard"]
fn insert_copies_and_pastes_in_explorer() {
    require_own_clipboard();
    let _apartment = crate::shell::Apartment::ole().unwrap();
    let root = std::env::temp_dir().join(format!("rsexplorer-insert-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("one.txt"), "1").unwrap();
    let view = View::open(&root).unwrap();
    for (held, key, what) in [
        (VK_CONTROL, VK_INSERT, "Ctrl+Insert"),
        (VK_SHIFT, VK_INSERT, "Shift+Insert"),
        (VK_CONTROL, VIRTUAL_KEY(b'X'.into()), "Ctrl+X"),
    ] {
        let taken = view.press(held, key);
        let names = tree(&root).into_keys().collect::<Vec<_>>();
        println!("{what}: {taken:?}, {names:?}, {:?}", formats());
    }
    drop(view);
    let _ = fs::remove_dir_all(root);
}

fn run(side: Side, root: &Path) -> Vec<(String, String)> {
    let _ = fs::remove_dir_all(root);
    fs::create_dir_all(root.join("folder")).unwrap();
    fs::create_dir_all(root.join("to")).unwrap();
    for (name, text) in [
        ("one.txt", "1"),
        ("two.txt", "2"),
        (r"folder\inner.txt", "3"),
    ] {
        fs::write(root.join(name), text).unwrap();
    }
    let path = |name: &str| root.join(name);
    let mut steps = Vec::new();
    let mut note = |step: &str| {
        steps.push((format!("{step}, files"), format!("{:?}", tree(root))));
        steps.push((format!("{step}, clipboard"), formats().join(", ")));
        steps.push((format!("{step}, rows"), offered(&root.join("to"))));
    };
    side.put(&[path("one.txt"), path("folder")], false);
    note("copy a file and a folder");
    let before = unsafe { GetClipboardSequenceNumber() };
    side.paste(&path("to"), false);
    note("paste them");
    println!(
        "  {side:?}: pasting a copy changed the clipboard {} times",
        unsafe { GetClipboardSequenceNumber() } - before
    );
    side.paste(root, false);
    note("paste them beside themselves");
    side.put(&[path("one.txt"), path("folder")], false);
    side.paste(&path("to"), true);
    note("paste shortcuts to them");
    side.put(&[path("one.txt")], false);
    side.paste(root, true);
    note("paste a shortcut beside the file");
    side.put(&[path("two.txt")], true);
    note("cut a file");
    side.paste(&path("to"), false);
    note("paste it");
    side.put(&[path("folder")], true);
    side.paste(&path("to"), true);
    note("cut a folder and paste a shortcut");
    steps
}

#[test]
#[ignore = "needs a window station of its own, for it uses the clipboard"]
fn the_clipboard_works_as_explorers_does() {
    require_own_clipboard();
    let _apartment = crate::shell::Apartment::ole().unwrap();
    let base = std::env::temp_dir().join(format!("rsexplorer-clipboard-{}", std::process::id()));
    let explorer = run(Side::Explorer, &base.join("a"));
    let rsexplorer = run(Side::RSExplorer, &base.join("b"));
    let mut different = 0;
    for ((step, theirs), (_, ours)) in explorer.iter().zip(&rsexplorer) {
        if theirs == ours {
            println!("same: {step}\n    {ours}");
        } else {
            different += usize::from(step.ends_with("files"));
            println!("DIFFERENT: {step}\n    Explorer   {theirs}\n    RSExplorer {ours}");
        }
    }
    let _ = fs::remove_dir_all(base);
    assert_eq!(different, 0);
}
