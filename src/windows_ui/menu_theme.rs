//! Native popup menus are rendered by User32 in a theme independent of DWM's
//! caption color. Opt in for this process only, before the first menu is built.
//! The two optional UxTheme functions are also used by Microsoft PowerToys.

use windows::{
    Win32::System::{
        LibraryLoader::{GetModuleHandleW, GetProcAddress},
        SystemInformation::{GetVersionExW, OSVERSIONINFOW},
    },
    core::{PCSTR, w},
};

pub(super) fn follow_system() {
    // An isolated light-theme run needs the normal light UxTheme classes,
    // even if the interactive desktop currently prefers dark applications.
    if crate::fluent::Theme::test_palette().is_some_and(|t| !t.dark()) {
        return;
    }
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // UxTheme exports 135 and 136 are not a documented API. On Windows
    // versions prior to 1903 ordinal 135 had a different calling convention.
    if unsafe { GetVersionExW(&mut version) }.is_err()
        || version.dwMajorVersion != 10
        || version.dwBuildNumber < 18362
    {
        return;
    }
    let Ok(module) = (unsafe { GetModuleHandleW(w!("uxtheme.dll")) }) else {
        return;
    };
    let Some(mode) = (unsafe { GetProcAddress(module, PCSTR(135 as *const u8)) }) else {
        return;
    };
    let Some(flush) = (unsafe { GetProcAddress(module, PCSTR(136 as *const u8)) }) else {
        return;
    };
    type Mode = unsafe extern "system" fn(i32) -> i32;
    type Flush = unsafe extern "system" fn();
    // AllowDark follows AppsUseLightTheme, including subsequent changes.
    // Never force a palette over Windows high-contrast mode.
    unsafe {
        let prefer: Mode = std::mem::transmute(mode);
        let flush: Flush = std::mem::transmute(flush);
        prefer(1);
        flush();
    }
}
