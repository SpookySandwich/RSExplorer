//! What Windows makes of the text in an address bar: the names it completes it with, the
//! programs and pages it opens, and the boxes it shows when there is nothing to open.
use super::{Apartment, capture, confirm, folder};
use crate::listing::{self, sources};
use crate::locale::{Text, tr};
use std::path::{Path, PathBuf};
use windows::{
    Win32::{
        Foundation::HWND,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IEnumString},
        UI::Shell::{
            ACLO_CURRENTDIR, ACLO_DESKTOP, ACLO_FAVORITES, ACLO_MYCOMPUTER, FOLDERID_Contacts,
            FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Links,
            FOLDERID_Music, FOLDERID_Pictures, FOLDERID_PublicDocuments, FOLDERID_PublicMusic,
            FOLDERID_PublicPictures, FOLDERID_PublicVideos, FOLDERID_Videos, IACList2,
            ICurrentWorkingDirectory, IShellItem, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC,
            SHCreateItemFromParsingName, SHELLEXECUTEINFOW, SHValidateUNC, SIGDN,
            SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_FILESYSPATH, ShellExecuteExW, URL_APPLY_DEFAULT,
            URL_APPLY_GUESSSCHEME, UrlApplySchemeW, VALIDATEUNC_CONNECT,
        },
        UI::WindowsAndMessaging::SW_SHOWNORMAL,
    },
    core::{GUID, HSTRING, Interface, PCWSTR, PWSTR},
};

/// The lists behind every address box of Windows: names in the namespace, and what was typed in
/// the Run dialog.
const NAMES: GUID = GUID::from_u128(0x03c036f1_a186_11d0_824a_00aa005b4383);
const RUN_HISTORY: GUID = GUID::from_u128(0x6756a641_de71_11d0_831b_00aa005b4383);

/// Folders Explorer knows by name wherever it is.
const KNOWN: [GUID; 12] = [
    FOLDERID_Contacts,
    FOLDERID_Desktop,
    FOLDERID_Documents,
    FOLDERID_Downloads,
    FOLDERID_Links,
    FOLDERID_Music,
    FOLDERID_Pictures,
    FOLDERID_Videos,
    FOLDERID_PublicDocuments,
    FOLDERID_PublicMusic,
    FOLDERID_PublicPictures,
    FOLDERID_PublicVideos,
];

const TYPED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\TypedPaths";
/// How many typed addresses Explorer keeps.
const KEPT: usize = 26;

/// The addresses typed in Explorer and here, the latest first.
pub(crate) fn history() -> Vec<String> {
    if capture::made_up() {
        return Vec::new();
    }
    let key = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).open_subkey(TYPED);
    let Ok(key) = key else { return Vec::new() };
    (1..=KEPT)
        .filter_map(|index| key.get_value(format!("url{index}")).ok())
        .collect()
}

/// Puts an address that was typed, and opened, at the head of that list.
pub(crate) fn remember(address: &str) {
    // The list is the user's own. A test that types an address leaves no trace in it.
    if capture::active() || capture::made_up() {
        return;
    }
    let kept = with_latest(address, history());
    let key = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).create_subkey(TYPED);
    let Ok((key, _)) = key else { return };
    for (index, address) in kept.iter().enumerate() {
        let _ = key.set_value(format!("url{}", index + 1), address);
    }
}

fn with_latest(address: &str, mut kept: Vec<String>) -> Vec<String> {
    kept.retain(|old| !old.eq_ignore_ascii_case(address));
    kept.insert(0, address.to_owned());
    kept.truncate(KEPT);
    kept
}

/// Everything Explorer completes text with that begins with `folder`, in its order. `folder` is
/// the typed text up to its last separator, which its children repeat as it was typed. Without
/// one these are the names of the folder in view, of This PC, of the desktop and of the links,
/// with all that was typed before.
pub(crate) fn completions(folder: &str, here: &Path) -> Vec<String> {
    let Ok(_apartment) = Apartment::ole() else {
        return Vec::new();
    };
    if capture::made_up() && folder.is_empty() {
        return Vec::new();
    }
    let mut names = children(folder, here).unwrap_or_default();
    if capture::made_up() {
        return in_order(names);
    }
    if folder.is_empty() {
        for name in &mut names {
            if let Some(label) = drive(name).and_then(|root| listing::shell_name(&root)) {
                *name = label;
            }
        }
        names.extend(known().map(|(name, _)| name));
    }
    let typed: windows::core::Result<IEnumString> =
        unsafe { CoCreateInstance(&RUN_HISTORY, None, CLSCTX_INPROC_SERVER) };
    if let Ok(typed) = typed {
        each(&typed, |line| {
            names.push(line.trim_end().to_owned());
            true
        });
    }
    names.extend(history());
    in_order(names)
}

fn in_order(mut names: Vec<String>) -> Vec<String> {
    // By the code of each capital letter, which sets a_b after aZb and a10 before a2.
    names.sort_by_cached_key(|name| name.to_uppercase());
    names.dedup_by_key(|name| name.to_uppercase());
    names
}

fn children(folder: &str, here: &Path) -> windows::core::Result<Vec<String>> {
    let mut names = Vec::new();
    unsafe {
        let list: IEnumString = CoCreateInstance(&NAMES, None, CLSCTX_INPROC_SERVER)?;
        let options = list.cast::<IACList2>()?;
        let mut from = ACLO_MYCOMPUTER.0 | ACLO_DESKTOP.0 | ACLO_FAVORITES.0;
        if here.is_absolute() {
            from |= ACLO_CURRENTDIR.0;
            list.cast::<ICurrentWorkingDirectory>()?
                .SetDirectory(&HSTRING::from(here))?;
        }
        options.SetOptions(from as u32)?;
        list.Reset()?;
        if !folder.is_empty() {
            options.Expand(&HSTRING::from(folder))?;
        }
        // The children come first, and all other names after them.
        each(&list, |name| {
            let below = name
                .get(..folder.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(folder));
            if below {
                names.push(name);
            }
            below
        });
    }
    Ok(names)
}

fn each(list: &IEnumString, mut next: impl FnMut(String) -> bool) {
    loop {
        let mut item = [PWSTR::null()];
        let mut count = 0;
        let found = unsafe { list.Next(&mut item, Some(&mut count)) };
        if found.is_err() || count == 0 || item[0].is_null() {
            return;
        }
        let text = unsafe { item[0].to_string() };
        unsafe { CoTaskMemFree(Some(item[0].0.cast())) };
        if let Ok(text) = text
            && !next(text)
        {
            return;
        }
    }
}

fn known() -> impl Iterator<Item = (String, PathBuf)> {
    KNOWN.iter().filter_map(|id| {
        let path = listing::known_folder(id)?;
        Some((listing::shell_name(&path)?, path))
    })
}

/// "C:" alone, as the root of that drive.
fn drive(text: &str) -> Option<PathBuf> {
    let letter = text.strip_suffix(':')?;
    let one = letter.len() == 1 && letter.as_bytes()[0].is_ascii_alphabetic();
    one.then(|| PathBuf::from(format!(r"{letter}:\")))
}

/// The folder a place has the name of, or one below it: "Documents", "DATA (D:)" or
/// "Libraries\Music".
fn place(text: &str) -> Option<PathBuf> {
    let (name, below) = text.split_once(['\\', '/']).unwrap_or((text, ""));
    let named = |(label, path): (String, PathBuf)| label.eq_ignore_ascii_case(name).then_some(path);
    let drives = || {
        ('A'..='Z')
            .map(|letter| PathBuf::from(format!(r"{letter}:\")))
            .filter(|root| root.exists())
            .filter_map(|root| Some((listing::shell_name(&root)?, root)))
    };
    let found = known()
        .find_map(named)
        .or_else(|| sources::desktop_folders(true).into_iter().find_map(named))
        .or_else(|| drives().find_map(named))
        .or_else(|| listing::namespace_path(name).map(PathBuf::from))?;
    if below.is_empty() {
        return Some(found);
    }
    if found.is_absolute() && sources::libraries_root() != Some(&found) {
        return Some(found.join(below));
    }
    if found == Path::new(crate::places_tree::THIS_PC_PLACE) {
        return drive(below).or_else(|| place(below));
    }
    listing::tree_children(&found, true)
        .into_iter()
        .find(|child| child.name.eq_ignore_ascii_case(below))
        .map(|child| child.path)
}

/// Does what Explorer does with text that is neither a folder nor a file. Answers with a place
/// that has that name, or with nothing once a program or a page has it or a box has said that
/// there is nothing to find.
pub(crate) fn open(text: &str, here: &Path, owner: Option<isize>) -> Option<Found> {
    let _apartment = Apartment::ole().ok()?;
    let text = text.trim();
    let name = text.trim_matches('"');
    if reads(name) {
        let found = find(name);
        if found.is_none()
            && let Some(owner) = owner
        {
            confirm::cannot_find(owner, name);
        }
        return found;
    }
    if text.starts_with(r"\\") || text.starts_with("//") {
        let mut path: Vec<u16> = text.replace('/', "\\").encode_utf16().chain([0]).collect();
        let owner = owner.map(|handle| HWND(handle as *mut _));
        // Windows says what is wrong with the network, and offers to look into it.
        let _ = unsafe { SHValidateUNC(owner, PWSTR(path.as_mut_ptr()), VALIDATEUNC_CONNECT) };
        return None;
    }
    let started = if scheme(text) {
        start(text, "", here)
    } else {
        let path = names_a_path(text);
        if let Some(place) = place(text).filter(|place| !place.is_absolute() || place.exists()) {
            return Some(Found::Folder(place));
        }
        let (program, arguments) = command(text, |file| here.join(file).is_file());
        // A folder of that name is no program, and Windows would open it in Explorer.
        !here.join(program).is_dir() && start(program, arguments, here)
            || !path && web_address(text).is_some_and(|address| start(&address, "", here))
    };
    if !started && let Some(owner) = owner {
        confirm::cannot_find(owner, text);
    }
    None
}

/// "http:" and the like. A single letter is a drive.
fn scheme(text: &str) -> bool {
    text.split_once(':').is_some_and(|(name, _)| {
        name.len() > 1
            && name.as_bytes()[0].is_ascii_alphabetic()
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"+-.".contains(&c))
    })
}

/// Whether text can only mean something in the file system, so that no page is looked for.
fn names_a_path(text: &str) -> bool {
    let text = text.trim_start_matches('"');
    text.contains('\\') || text.as_bytes().get(1) == Some(&b':') || text.starts_with("::")
}

/// A program and what it is given. A path without quotes may have spaces of its own: it ends at
/// the first one where it names a file.
fn command(text: &str, is_file: impl Fn(&str) -> bool) -> (&str, &str) {
    if let Some((program, rest)) = text.strip_prefix('"').and_then(|t| t.split_once('"')) {
        return (program, rest.trim_start());
    }
    let mut spaces = text.match_indices(' ').map(|(at, _)| at);
    let end = if names_a_path(text) {
        spaces.find(|&at| is_file(&text[..at]))
    } else {
        spaces.next()
    };
    end.map_or((text, ""), |at| (&text[..at], text[at..].trim_start()))
}

/// The page Windows takes text for that is nothing else: "example.com" is "http://example.com".
fn web_address(text: &str) -> Option<String> {
    let text = HSTRING::from(text.replace(' ', "%20"));
    let mut address = [0_u16; 2084];
    let mut length = address.len() as u32;
    unsafe {
        UrlApplySchemeW(
            &text,
            PWSTR(address.as_mut_ptr()),
            &mut length,
            URL_APPLY_GUESSSCHEME | URL_APPLY_DEFAULT,
        )
    }
    .ok()?;
    String::from_utf16(address.get(..length as usize)?).ok()
}

fn start(file: &str, arguments: &str, folder: &Path) -> bool {
    if capture::allow_operation("Open a typed address").is_err() {
        return true;
    }
    let file = HSTRING::from(file);
    let arguments = HSTRING::from(arguments);
    let folder = HSTRING::from(if folder.is_absolute() {
        folder
    } else {
        Path::new("")
    });
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        lpDirectory: PCWSTR(folder.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.is_ok()
}

pub(crate) enum Found {
    /// A folder on a disk.
    Folder(PathBuf),
    /// Something only Windows can show, by the name to give it.
    Windows(String),
}

/// Whether to ask the Shell about an address. This looks nothing up.
pub(crate) fn reads(input: &str) -> bool {
    let starts = |prefix: &str| {
        input
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    };
    starts("shell:") || starts("::{") || within_control_panel(input).is_some()
}

fn same(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// What follows the name of Control Panel.
fn within_control_panel(input: &str) -> Option<&str> {
    let (head, tail) = input.split_once('\\').unwrap_or((input, ""));
    same(head, tr(Text::ControlPanel)).then_some(tail)
}

/// The Shell's name for a part of Control Panel. The names on screen are not names it can parse.
fn section(tail: &str) -> Option<String> {
    let mut place = crate::listing::CONTROL_PANEL.to_owned();
    for wanted in tail.split('\\').filter(|part| !part.is_empty()) {
        let mut found = None;
        folder::walk(&place, tr(Text::ControlPanel), |child| {
            if child.name().is_some_and(|name| same(&name, wanted)) {
                found = child.path();
            }
            found.is_none()
        })
        .ok()?;
        place = found?.into_os_string().into_string().ok()?;
    }
    Some(place)
}

/// Asks the Shell, which can take a while. Only a worker may.
fn find(input: &str) -> Option<Found> {
    let _apartment = Apartment::ole().ok()?;
    let name = match within_control_panel(input) {
        Some(tail) => section(tail)?,
        None => input.to_owned(),
    };
    let item: IShellItem =
        unsafe { SHCreateItemFromParsingName(&HSTRING::from(name), None) }.ok()?;
    let said = |form: SIGDN| {
        let raw = unsafe { item.GetDisplayName(form) }.ok()?;
        let text = unsafe { raw.to_string() }.ok();
        unsafe { CoTaskMemFree(Some(raw.0.cast())) };
        text.filter(|text| !text.is_empty())
    };
    if let Some(path) = said(SIGDN_FILESYSPATH) {
        return Some(Found::Folder(path.into()));
    }
    said(SIGDN_DESKTOPABSOLUTEPARSING).map(|name| Found::Windows(format!("shell:{name}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stand_in_the_order_of_explorers_list() {
        let explorer = [
            ".dot",
            "A b",
            "a-b",
            "a10",
            "a2",
            "ab",
            "afile.txt",
            "ahidden",
            "aZb",
            "a_b",
            "z",
            "éa",
        ];
        let mut mixed: Vec<String> = explorer.iter().rev().map(|n| n.to_string()).collect();
        mixed.push("AB".into());
        assert_eq!(in_order(mixed), explorer);
        let paths = [r"D:\a\one", r"D:\a\one-b", r"D:\a\one\two"];
        assert_eq!(in_order(paths.map(String::from).to_vec()), paths);
    }

    #[test]
    fn a_typed_address_moves_to_the_head_of_the_list() {
        let kept = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            with_latest(r"d:\B", kept(&["C:\\", r"D:\b", "Home"])),
            [r"d:\B", "C:\\", "Home"]
        );
        let full: Vec<_> = (0..KEPT).map(|n| n.to_string()).collect();
        let next = with_latest("new", full);
        assert_eq!((next.len(), next[KEPT - 1].as_str()), (KEPT, "24"));
    }

    #[test]
    fn text_is_told_apart_as_explorer_does() {
        assert!(scheme("https://example.com") && scheme("ms-settings:display"));
        assert!(!scheme(r"C:\Windows") && !scheme("winver") && !scheme("::{guid}"));
        for path in [r"report a.txt\x", r"Q:\", "C:/x", "::{guid}", r#""C:\a b""#] {
            assert!(names_a_path(path), "{path}");
        }
        assert!(!names_a_path("nosuchword") && !names_a_path("no such words"));
        assert_eq!(drive("d:"), Some(PathBuf::from(r"d:\")));
        assert_eq!((drive("d:x"), drive("dd:")), (None, None));
    }

    #[test]
    fn a_program_is_parted_from_what_it_is_given() {
        let file = |text: &str| text == r"C:\Program Files\a.exe";
        assert_eq!(command("winver /x", file), ("winver", "/x"));
        assert_eq!(command("winver", file), ("winver", ""));
        assert_eq!(
            command(r"C:\Program Files\a.exe /x y", file),
            (r"C:\Program Files\a.exe", "/x y")
        );
        assert_eq!(command(r"C:\no such /x", file), (r"C:\no such /x", ""));
        assert_eq!(command(r#""C:\a b.exe" /x"#, file), (r"C:\a b.exe", "/x"));
    }

    #[test]
    fn windows_makes_a_page_of_a_word() {
        assert_eq!(
            web_address("nosuchword").as_deref(),
            Some("http://nosuchword")
        );
        assert_eq!(
            web_address("www.example.com").as_deref(),
            Some("http://www.example.com")
        );
    }

    #[test]
    fn windows_completes_what_was_typed_with_the_same_separators() {
        let folder =
            std::env::temp_dir().join(format!("rsexplorer-address-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("inner")).unwrap();
        std::fs::write(folder.join("file.txt"), b"x").unwrap();
        let typed = format!("{}/", folder.display());
        let _apartment = Apartment::ole().unwrap();
        let below = in_order(children(&typed, &folder).unwrap());
        let here = children("", &folder).unwrap();
        std::fs::remove_file(folder.join("file.txt")).unwrap();
        std::fs::remove_dir(folder.join("inner")).unwrap();
        std::fs::remove_dir(&folder).unwrap();
        assert_eq!(below, [format!("{typed}file.txt"), format!("{typed}inner")]);
        assert!(here.iter().any(|name| name == "inner"));
    }

    #[test]
    fn only_names_of_the_shell_are_asked_about() {
        let panel = tr(Text::ControlPanel);
        for input in [
            "shell:Fonts",
            "SHELL:nonsense",
            "::{26EE0668-A00A-44D7-9371-BEB064C98683}",
            panel,
            &panel.to_uppercase(),
            &format!(r"{panel}\Programs"),
        ] {
            assert!(reads(input), "{input}");
        }
        for input in [r"C:\Control Panel", "Music", "", r"..\shell:", "::home"] {
            assert!(!reads(input), "{input}");
        }
    }

    #[test]
    fn the_shell_finds_folders_and_what_only_windows_shows() {
        let windows = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap();
        assert!(matches!(find("shell:Windows"), Some(Found::Folder(path))
            if path.to_string_lossy().eq_ignore_ascii_case(&windows.to_string_lossy())));
        assert!(find("shell:nonsense").is_none());
        let panel = tr(Text::ControlPanel);
        let Some(Found::Windows(root)) = find(panel) else {
            panic!("Control Panel is not where it was");
        };
        assert!(root.starts_with("shell:::{"));
        // By whatever name Windows has for its first part, in any language.
        let mut first = None;
        folder::walk(crate::listing::CONTROL_PANEL, panel, |child| {
            first = child.name();
            first.is_none()
        })
        .unwrap();
        let typed = format!(r"{panel}\{}", first.unwrap());
        let Some(Found::Windows(part)) = find(&typed) else {
            panic!("a part of Control Panel was not found");
        };
        assert!(part.len() > root.len() && part.starts_with("shell:::{"));
        assert!(find(&format!(r"{panel}\No such part")).is_none());
    }
}
