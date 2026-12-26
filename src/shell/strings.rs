//! Reads Explorer's own labels out of Windows, in the display language.

use std::sync::Mutex;
use windows::{
    Win32::{
        Foundation::HMODULE,
        Globalization::{
            GetUserPreferredUILanguages, MUI_LANGUAGE_NAME, SetProcessPreferredUILanguages,
        },
        System::LibraryLoader::{
            LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_AS_IMAGE_RESOURCE, LOAD_LIBRARY_SEARCH_SYSTEM32,
            LoadLibraryExW,
        },
        UI::{Shell::SHLoadIndirectString, WindowsAndMessaging::LoadStringW},
    },
    core::{HSTRING, PCWSTR, PWSTR},
};

/// The package whose command bar and menus Explorer shows. RSExplorer draws its artwork too.
const PACKAGE: &str = "MicrosoftWindows.Client.FileExp";
/// Longer than any label. Windows cuts a string that does not fit.
const LONGEST: usize = 2048;

/// The language Windows is displayed in, such as `zh-CN`. Empty if Windows will not say.
pub(crate) fn display_language() -> String {
    let mut count = 0;
    let mut units = [0u16; 512];
    let mut size = units.len() as u32;
    let result = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            Some(PWSTR(units.as_mut_ptr())),
            &mut size,
        )
    };
    match result {
        Ok(()) if count > 0 => text(&units),
        _ => String::new(),
    }
}

/// Ask Windows for its own text in `tag` for the rest of this process.
pub(crate) fn prefer(tag: &str) {
    let list: Vec<u16> = tag.encode_utf16().chain([0, 0]).collect();
    let _ =
        unsafe { SetProcessPreferredUILanguages(MUI_LANGUAGE_NAME, PCWSTR(list.as_ptr()), None) };
}

/// `source` is a row of `locales/windows.toml`: `module,id` or `ui:name`.
pub(crate) fn read(source: &str) -> Option<String> {
    if let Some(name) = source.strip_prefix("ui:") {
        return named(name);
    }
    let (module, id) = source.split_once(',')?;
    let module = module_handle(module)?;
    let mut units = [0u16; LONGEST];
    let length = unsafe {
        LoadStringW(
            Some(module.into()),
            id.parse().ok()?,
            PWSTR(units.as_mut_ptr()),
            units.len() as i32,
        )
    };
    (length > 0).then(|| text(&units))
}

/// Map a system module for its resources only. None of its code runs. The few
/// used stay mapped, as they do in every process with a Shell dialog.
fn module_handle(name: &str) -> Option<HMODULE> {
    static MODULES: Mutex<Vec<(String, usize)>> = Mutex::new(Vec::new());
    let mut modules = MODULES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, handle)) = modules.iter().find(|(known, _)| known == name) {
        return Some(HMODULE(*handle as _));
    }
    let handle = unsafe {
        LoadLibraryExW(
            &HSTRING::from(format!("{name}.dll")),
            None,
            LOAD_LIBRARY_AS_DATAFILE
                | LOAD_LIBRARY_AS_IMAGE_RESOURCE
                | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    }
    .ok()?;
    modules.push((name.to_owned(), handle.0 as usize));
    Some(handle)
}

/// A dialog of a system module, in the display language. It stays mapped for as long as the
/// process runs.
pub(crate) fn dialog(
    module: &str,
    id: u16,
) -> Option<*const windows::Win32::UI::WindowsAndMessaging::DLGTEMPLATE> {
    use windows::Win32::{
        System::LibraryLoader::{FindResourceW, LoadResource, LockResource},
        UI::WindowsAndMessaging::RT_DIALOG,
    };
    let module = module_handle(module)?;
    let template = unsafe {
        let found = FindResourceW(Some(module), PCWSTR(usize::from(id) as _), RT_DIALOG);
        LockResource(LoadResource(Some(module), found).ok()?)
    };
    (!template.is_null()).then(|| template.cast_const().cast())
}

fn named(name: &str) -> Option<String> {
    // The resource loader is a COM client, and any thread may ask for a label.
    let _apartment = super::Apartment::initialize().ok();
    let windows = std::env::var("SystemRoot").ok()?;
    let source = format!(
        r"@{{{windows}\SystemApps\{PACKAGE}_cw5n1h2txyewy\resources.pri?ms-resource://{PACKAGE}/FileExplorerExtensions/Resources/{name}}}"
    );
    indirect(&source)
}

/// A string by its address in a package, `@{package?ms-resource://…}`. The caller owns the
/// thread's COM apartment.
pub(crate) fn indirect(source: &str) -> Option<String> {
    let mut units = [0u16; LONGEST];
    unsafe { SHLoadIndirectString(&HSTRING::from(source), &mut units, None) }.ok()?;
    Some(text(&units)).filter(|text| !text.is_empty())
}

fn text(units: &[u16]) -> String {
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}
