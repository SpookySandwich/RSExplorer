//! Resolve what a person can type or paste in the address bar. The filesystem resolver
//! still owns path normalization, including verbatim paths and drive-relative addresses.

use std::path::{Path, PathBuf};

use crate::listing;
pub(crate) use crate::listing::namespace_path;

/// The shell may redirect a known folder to a different volume or a sync provider.
/// Resolve the actual location instead of guessing its name under the profile.
pub(crate) fn known_address(input: &str) -> Option<PathBuf> {
    use windows::Win32::UI::Shell::*;
    if let Some(path) = listing::sources::library_address(input) {
        return Some(path);
    }
    let prefix = input.get(..6)?;
    if !prefix.eq_ignore_ascii_case("shell:") {
        return None;
    }
    let (name, tail) = input[6..]
        .split_once(['\\', '/'])
        .unwrap_or((&input[6..], ""));
    let folder = match name.to_ascii_lowercase().as_str() {
        "desktop" | "desktopdirectory" => FOLDERID_Desktop,
        "downloads" => FOLDERID_Downloads,
        "personal" | "documents" => FOLDERID_Documents,
        "my pictures" | "pictures" => FOLDERID_Pictures,
        "my music" | "music" => FOLDERID_Music,
        "my video" | "videos" => FOLDERID_Videos,
        "profile" => FOLDERID_Profile,
        "onedrive" => FOLDERID_OneDrive,
        "appdata" => FOLDERID_RoamingAppData,
        "local appdata" => FOLDERID_LocalAppData,
        "windows" => FOLDERID_Windows,
        "programfiles" => FOLDERID_ProgramFiles,
        "startup" => FOLDERID_Startup,
        "sendto" => FOLDERID_SendTo,
        "recent" => FOLDERID_Recent,
        _ => return None,
    };
    let base = listing::known_folder(&folder)?;
    Some(listing::resolve_address(tail, &base))
}

fn expanded_path(input: &str) -> Option<String> {
    use windows::{Win32::System::Environment::ExpandEnvironmentStringsW, core::PCWSTR};
    input.matches('%').nth(1)?;
    let text = input.encode_utf16().chain([0]).collect::<Vec<_>>();
    let source = PCWSTR(text.as_ptr());
    // Windows counts the NUL terminator. The environment can change between the two calls.
    let len = unsafe { ExpandEnvironmentStringsW(source, None) };
    if !(1..=32_768).contains(&len) {
        return None;
    }
    let mut dest = vec![0; len as usize];
    let written = unsafe { ExpandEnvironmentStringsW(source, Some(&mut dest)) };
    if !(1..=len).contains(&written) {
        return None;
    }
    String::from_utf16(&dest[..written as usize - 1]).ok()
}

/// The path a file: address stands for.
fn local_url(input: &str) -> Option<String> {
    use windows::{
        Win32::UI::Shell::PathCreateFromUrlW,
        core::{HSTRING, PWSTR},
    };
    if !input.get(..5)?.eq_ignore_ascii_case("file:") {
        return None;
    }
    let mut path = vec![0; 2084.max(input.len() + 1)];
    let mut length = path.len() as u32;
    unsafe {
        PathCreateFromUrlW(
            &HSTRING::from(input),
            PWSTR(path.as_mut_ptr()),
            &mut length,
            0,
        )
    }
    .ok()?;
    String::from_utf16(path.get(..length as usize)?).ok()
}

/// The address, if only the Shell can say what it is.
pub(crate) fn shell_address(input: &str) -> Option<&str> {
    let typed = input.trim().trim_matches('"');
    (crate::shell::address::reads(typed)
        && namespace_path(typed).is_none()
        && known_address(typed).is_none())
    .then_some(typed)
}

pub(crate) fn resolve_address(input: &str, base: &Path) -> PathBuf {
    if input == base.to_string_lossy() || input.trim().is_empty() {
        return base.to_owned();
    }
    // A path that was pasted often brings a space along. One that belongs to a name is in quotes.
    let trimmed = input.trim();
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|tail| tail.strip_suffix('"'))
        .unwrap_or(trimmed);
    if let Some(page) = namespace_path(unquoted) {
        return PathBuf::from(page);
    }
    if let Some(path) = known_address(unquoted) {
        return path;
    }
    let expanded = expanded_path(trimmed).or_else(|| local_url(trimmed));
    let path = listing::resolve_address(expanded.as_deref().unwrap_or(trimmed), base);
    own_desktop(&path).unwrap_or(path)
}

/// The desktop in the user's folder is the desktop wherever it was moved to, and of these
/// folders the only one Explorer treats so.
fn own_desktop(path: &Path) -> Option<PathBuf> {
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Profile};
    if !path.file_name()?.eq_ignore_ascii_case("Desktop") {
        return None;
    }
    let own = listing::known_folder(&FOLDERID_Profile)?;
    listing::paths::same_path(path.parent()?, &own)
        .then(|| listing::known_folder(&FOLDERID_Desktop))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locale::{Text, tr};
    use crate::places_tree::THIS_PC_PLACE;

    #[test]
    fn typed_shell_names_and_page_titles_steer_existing_pages() {
        for (name, expected) in [
            (tr(Text::ThisPc), THIS_PC_PLACE),
            (tr(Text::Desktop), listing::DESKTOP_PLACE),
            ("shell:Desktop", listing::DESKTOP_PLACE),
            ("sHeLl:MyComputerFolder", THIS_PC_PLACE),
            (
                "shell:::{F874310E-B6B7-47DC-BC84-B9E6B38F5903}",
                listing::HOME_PLACE,
            ),
            (
                "::{e88865ea-0e1c-4e20-9aa6-edcd0212c87c}",
                listing::GALLERY_PLACE,
            ),
            ("SHELL:RecycleBinFolder", listing::RECYCLE_PLACE),
            ("::Linux", listing::LINUX_PLACE),
            (&format!("{}\\", tr(Text::Network)), listing::NETWORK_PLACE),
        ] {
            assert_eq!(namespace_path(name), Some(expected));
            assert_eq!(
                resolve_address(name, Path::new(r"C:\Music")),
                Path::new(expected)
            );
        }
        assert_eq!(namespace_path(r"C:\Desktop\Home"), None);
        assert_eq!(namespace_path(r".\Gallery"), None);
        assert_eq!(namespace_path("shell:UnknownPlace"), None);
    }

    #[test]
    fn pages_and_known_folders_are_not_asked_of_the_shell() {
        for typed in [
            "shell:RecycleBinFolder",
            "shell:Downloads",
            "This PC",
            r"D:\Data",
        ] {
            assert_eq!(shell_address(typed), None);
        }
        assert_eq!(shell_address("\"shell:Fonts\""), Some("shell:Fonts"));
    }

    #[test]
    fn libraries_go_by_the_names_the_shell_has_for_them() {
        let Some(root) = listing::sources::libraries_root() else {
            return;
        };
        for name in [
            "shell:Libraries",
            "SHELL:libraries\\",
            "::{031e4825-7b94-4dc3-b131-e946b44c8dd5}",
            "shell:::{031E4825-7B94-4DC3-B131-E946B44C8DD5}",
        ] {
            assert_eq!(known_address(name).as_deref(), Some(root), "{name}");
            assert_eq!(shell_address(name), None);
        }
        for name in ["Libraries", r"shell:Libraries\No such.library-ms"] {
            assert_eq!(known_address(name), None, "{name}");
        }
    }

    #[test]
    fn a_file_address_is_the_path_it_stands_for() {
        let base = Path::new(r"C:\Base");
        for (typed, path) in [
            ("file:///D:/Some/A%20folder", r"D:\Some\A folder"),
            ("FILE:///D:/", r"D:\"),
            ("file://server/share/a", r"\\server\share\a"),
        ] {
            assert_eq!(resolve_address(typed, base), Path::new(path), "{typed}");
        }
        assert_eq!(local_url("https://example.com"), None);
    }

    #[test]
    fn spaces_round_an_address_are_not_part_of_it() {
        let base = Path::new(r"D:\Data\Archive");
        for typed in [
            r"C:\Users\Public ",
            r"  C:\Users\Public",
            "\tC:\\Users\\Public\r\n",
            r#" "C:\Users\Public" "#,
            "C:/Users/Public ",
        ] {
            assert_eq!(
                resolve_address(typed, base),
                Path::new(r"C:\Users\Public"),
                "{typed}"
            );
        }
        assert_eq!(resolve_address(" Photo ", base), base.join("Photo"));
        if let Some(root) = std::env::var_os("SystemRoot") {
            assert_eq!(resolve_address(" %SystemRoot% ", base), Path::new(&root));
        }
        // Between quotes a space at the end belongs to the name.
        assert_eq!(
            resolve_address(r#""C:\Users\Public ""#, base).as_os_str(),
            Path::new(r"\\?\C:\Users\Public ").as_os_str()
        );
    }

    #[test]
    fn typed_filesystem_addresses_retain_windows_path_rules() {
        let base = Path::new(r"D:\Data\Archive");
        assert_eq!(
            resolve_address(r"..\Photo", base),
            Path::new(r"D:\Data\Photo")
        );
        assert_eq!(resolve_address("C:", base), Path::new(r"C:\"));
        assert_eq!(resolve_address(r".\Home", base), base.join("Home"));
        assert_eq!(
            resolve_address(r"\\host\share", base),
            Path::new(r"\\host\share")
        );
        assert_eq!(
            resolve_address(r#""C:\Users\A B""#, base),
            Path::new(r"C:\Users\A B")
        );
        if let Some(root) = std::env::var_os("SystemRoot") {
            assert_eq!(
                resolve_address(r"%SystemRoot%\System32", base),
                Path::new(&root).join("System32")
            );
        }
    }
}
