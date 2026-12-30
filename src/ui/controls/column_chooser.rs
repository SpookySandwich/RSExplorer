//! Native column checklist, in the dialog Windows itself has for it. Windows owns
//! its words, keyboard traversal, check boxes, accessibility and per-monitor
//! dialog scaling. The data is a private draft until the user accepts, so Esc,
//! Cancel and the close button are identical.
use crate::shell::windows_error;
use std::cell::RefCell;
use windows::Win32::Foundation::{ERROR_CAN_NOT_COMPLETE, ERROR_RESOURCE_NAME_NOT_FOUND};
use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, WPARAM},
        UI::{Controls::*, Input::KeyboardAndMouse::EnableWindow, WindowsAndMessaging::*},
    },
    core::PWSTR,
};

/// Choose Details in shell32, and its controls.
const TEMPLATE: u16 = 1096;
const LIST: i32 = 1001;
const UP: i32 = 1003;
const DOWN: i32 = 1004;
const WIDTH: i32 = 1005;
const SHOW: i32 = 1006;
const HIDE: i32 = 1007;
/// The widest that can be typed is 999.
const DIGITS: usize = 3;

pub(crate) struct Column {
    pub key: usize,
    pub label: String,
    pub visible: bool,
    pub required: bool,
    /// 0 for a detail that is not shown. It gets the width it has by default.
    pub pixels: u32,
}

/// The order of the details that are not shown.
pub(crate) fn by_label(a: &str, b: &str) -> std::cmp::Ordering {
    use windows::{Win32::UI::Shell::StrCmpLogicalW, core::HSTRING};
    unsafe { StrCmpLogicalW(&HSTRING::from(a), &HSTRING::from(b)) }.cmp(&0)
}

struct Draft {
    rows: Vec<Column>,
    selected: usize,
}

pub(crate) fn show(owner: isize, rows: Vec<Column>) -> Result<Option<Vec<Column>>, String> {
    let owner = HWND(owner as *mut _);
    if rows.is_empty() || !unsafe { IsWindow(Some(owner)) }.as_bool() {
        return Ok(None);
    }
    let Some(template) = crate::shell::strings::dialog("shell32", TEMPLATE) else {
        return Err(windows_error(
            ERROR_RESOURCE_NAME_NOT_FOUND,
            "Windows has no Choose Details dialog",
        ));
    };
    let draft = RefCell::new(Draft { rows, selected: 0 });
    // DialogBox stays on this thread and finishes all callbacks before it
    // returns. No borrowed objects or UI handles leave the callback thread.
    let answer = unsafe {
        let common = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_LISTVIEW_CLASSES,
        };
        if !InitCommonControlsEx(&common).as_bool() {
            return Err(windows_error(
                ERROR_CAN_NOT_COMPLETE,
                "Could not initialize the Windows list control",
            ));
        }
        let instance = HINSTANCE(GetWindowLongPtrW(owner, GWLP_HINSTANCE) as *mut _);
        DialogBoxIndirectParamW(
            Some(instance),
            template,
            Some(owner),
            Some(dialog),
            LPARAM(std::ptr::from_ref(&draft) as isize),
        )
    };
    match answer {
        1 => Ok(Some(draft.into_inner().rows)),
        2 => Ok(None),
        _ => Err(crate::shell::failed(
            "Could not show Choose Details",
            windows::core::Error::from_thread(),
        )),
    }
}

fn list(window: HWND, message: u32, w: usize, l: isize) -> isize {
    unsafe { SendDlgItemMessageW(window, LIST, message, WPARAM(w), LPARAM(l)).0 }
}

impl Draft {
    fn render_row(&self, window: HWND, index: usize, insert: bool) {
        let row = &self.rows[index];
        let mut label: Vec<u16> = row.label.encode_utf16().chain([0]).collect();
        let focus = LVIS_SELECTED.0 | LVIS_FOCUSED.0;
        let mut item = LVITEMW {
            mask: LVIF_TEXT | LVIF_STATE,
            iItem: index as i32,
            pszText: PWSTR(label.as_mut_ptr()),
            stateMask: LIST_VIEW_ITEM_STATE_FLAGS(LVIS_STATEIMAGEMASK.0 | focus),
            state: LIST_VIEW_ITEM_STATE_FLAGS(if row.visible { 0x2000 } else { 0x1000 }),
            ..Default::default()
        };
        if self.selected == index {
            item.state.0 |= focus;
        }
        list(
            window,
            if insert {
                LVM_INSERTITEMW
            } else {
                LVM_SETITEMW
            },
            0,
            std::ptr::from_ref(&item) as isize,
        );
    }

    fn init(&self, window: HWND) {
        let flags = LVS_EX_CHECKBOXES | LVS_EX_DOUBLEBUFFER;
        list(window, LVM_SETEXTENDEDLISTVIEWSTYLE, 0, flags as isize);
        let column = LVCOLUMNW {
            mask: LVCF_WIDTH,
            cx: 1,
            ..Default::default()
        };
        list(
            window,
            LVM_INSERTCOLUMNW,
            0,
            std::ptr::from_ref(&column) as isize,
        );
        for i in 0..self.rows.len() {
            self.render_row(window, i, true);
        }
        list(
            window,
            LVM_SETCOLUMNWIDTH,
            0,
            LVSCW_AUTOSIZE_USEHEADER as isize,
        );
        // The common control may initialize check boxes after inserting a row.
        for (i, row) in self.rows.iter().enumerate() {
            if row.visible {
                self.render_row(window, i, false);
            }
        }
        unsafe {
            SendDlgItemMessageW(window, WIDTH, EM_SETLIMITTEXT, WPARAM(DIGITS), LPARAM(0));
        }
        self.sync(window);
    }

    fn sync(&self, window: HWND) {
        let row = &self.rows[self.selected];
        let enable = |id, allowed| unsafe {
            if let Ok(hwnd) = GetDlgItem(Some(window), id) {
                let _ = EnableWindow(hwnd, allowed);
            }
        };
        enable(UP, self.selected > 0);
        enable(SHOW, !row.visible);
        enable(HIDE, !row.required && row.visible);
        unsafe {
            let _ = SetDlgItemInt(window, WIDTH, row.pixels, false);
        }
    }

    fn action(&mut self, window: HWND, cmd: i32) {
        let i = self.selected;
        match cmd {
            SHOW | HIDE if !self.rows[i].required => self.rows[i].visible = cmd == SHOW,
            UP if i > 0 => self.selected -= 1,
            DOWN if i + 1 < self.rows.len() => self.selected += 1,
            _ => return,
        }
        if i != self.selected {
            self.rows.swap(i, self.selected);
            self.render_row(window, i, false);
        }
        self.render_row(window, self.selected, false);
        list(window, LVM_ENSUREVISIBLE, self.selected, 0);
        self.sync(window);
    }

    fn changed(&mut self, window: HWND, change: &NMLISTVIEW) {
        let i = change.iItem as usize;
        let Some(row) = self.rows.get_mut(i) else {
            return;
        };
        let diff = change.uOldState ^ change.uNewState;
        if diff & LVIS_STATEIMAGEMASK.0 != 0 {
            row.visible = row.required || change.uNewState & LVIS_STATEIMAGEMASK.0 == 0x2000;
            if row.required {
                self.render_row(window, i, false);
            }
        }
        if diff & LVIS_SELECTED.0 != 0 && change.uNewState & LVIS_SELECTED.0 != 0 {
            self.selected = i;
        }
        if self.selected == i {
            self.sync(window);
        }
    }
}

unsafe extern "system" fn dialog(window: HWND, msg: u32, w: WPARAM, l: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        unsafe {
            SetWindowLongPtrW(window, GWLP_USERDATA, l.0);
        }
    }
    let state = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) } as *const RefCell<Draft>;
    if state.is_null() {
        return 0;
    }
    // Programmatic list and edit updates issue synchronous nested notifications.
    // Ignore these rather than constructing aliased mutable references.
    let Ok(mut draft) = (unsafe { &*state }).try_borrow_mut() else {
        return 0;
    };
    match msg {
        WM_INITDIALOG => draft.init(window),
        WM_CLOSE => unsafe {
            let _ = EndDialog(window, 2);
        },
        WM_COMMAND => {
            let id = (w.0 & 0xffff) as i32;
            let event = (w.0 >> 16) as u32;
            if id == WIDTH && event == EN_CHANGE {
                let width = unsafe { GetDlgItemInt(window, WIDTH, None, false) };
                let i = draft.selected;
                if width > 0 {
                    draft.rows[i].pixels = width;
                }
            } else if event == BN_CLICKED {
                if id == IDOK.0 || id == IDCANCEL.0 {
                    unsafe {
                        let _ = EndDialog(window, id as isize);
                    }
                } else {
                    draft.action(window, id);
                }
            } else {
                return 0;
            }
        }
        WM_NOTIFY if w.0 == LIST as usize && l.0 != 0 => {
            let header = unsafe { &*(l.0 as *const NMHDR) };
            if header.code != LVN_ITEMCHANGED {
                return 0;
            }
            draft.changed(window, unsafe { &*(l.0 as *const NMLISTVIEW) });
        }
        WM_NCDESTROY => unsafe {
            SetWindowLongPtrW(window, GWLP_USERDATA, 0);
            return 0;
        },
        _ => return 0,
    }
    1
}
