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
