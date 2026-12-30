//! Prompts for actions the Shell cannot infer from one file operation.
//! Call from the worker running the operation, with the initiating window as owner.
use crate::locale::{Text, tr, trf};
use std::path::Path;
use windows::{
    Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{
            IDYES, IsWindow, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MessageBoxW,
        },
    },
    core::HSTRING,
};

fn ask(owner: Option<HWND>, title: &str, question: &str) -> bool {
    let Some(hwnd) = owner.filter(|h| unsafe { IsWindow(Some(*h)).as_bool() }) else {
        return false;
    };
    unsafe {
        MessageBoxW(
            Some(hwnd),
            &HSTRING::from(question),
            &HSTRING::from(title),
            MB_ICONWARNING | MB_YESNO | MB_DEFBUTTON2,
        ) == IDYES
    }
}

/// Tells the user that something failed, as Explorer does: Windows' words in a box over the
/// window it happened in.
pub(crate) fn report(owner: Option<isize>, title: &str, error: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK};
    let owner = owner
        .map(|handle| HWND(handle as *mut _))
        .filter(|h| unsafe { IsWindow(Some(*h)).as_bool() });
    unsafe {
        MessageBoxW(
            owner,
            &HSTRING::from(error),
            &HSTRING::from(title),
            MB_ICONERROR | MB_OK,
        );
    }
}

/// Explorer uses a native Task Dialog with a single OK button for an
/// unavailable location. The owner stays visible and is disabled by Windows.
pub(crate) fn location_unavailable(owner: isize, path: &Path) -> bool {
    let message = trf(Text::LocationHelp, &[&path.display()]);
    notice(owner, tr(Text::LocationUnavailable), &message, 278)
}

/// An address that is the name of nothing.
pub(crate) fn cannot_find(owner: isize, typed: &str) -> bool {
    let message = trf(Text::CannotFind, &[&typed]);
    notice(owner, tr(Text::ProgramName), &message, 0)
}

/// `width` is in dialog units. For 0 the dialog is as wide as its text.
fn notice(owner: isize, title: &str, message: &str, width: u32) -> bool {
    use windows::{
        Win32::UI::Controls::{
            TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TD_ERROR_ICON, TDCBF_OK_BUTTON,
            TDF_ALLOW_DIALOG_CANCELLATION, TDF_POSITION_RELATIVE_TO_WINDOW, TDF_SIZE_TO_CONTENT,
            TaskDialogIndirect,
        },
        core::PCWSTR,
    };
    let hwnd = HWND(owner as *mut _);
    if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
        return false;
    }
    let message = HSTRING::from(message);
    let title = HSTRING::from(title);
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: hwnd,
        pszWindowTitle: PCWSTR(title.as_ptr()),
        Anonymous1: TASKDIALOGCONFIG_0 {
            pszMainIcon: TD_ERROR_ICON,
        },
        pszContent: PCWSTR(message.as_ptr()),
        dwCommonButtons: TDCBF_OK_BUTTON,
        dwFlags: if width == 0 {
            TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW | TDF_SIZE_TO_CONTENT
        } else {
            TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW
        },
        cxWidth: width,
        ..Default::default()
    };
    unsafe { TaskDialogIndirect(&config, None, None, None) }.is_ok()
}

/// The most folders that open at once. How many files do is up to the command that opens them.
pub(crate) const FOLDER_LIMIT: usize = 15;

pub(super) fn remove_pc_icon(owner: Option<HWND>) -> bool {
    ask(
        owner,
        tr(Text::ConfirmDelete),
        &trf(Text::DeleteIconAsk, &[&tr(Text::ThisPc)]),
    )
}
