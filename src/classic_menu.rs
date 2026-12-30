//! Explorer's classic Win32 context menu: the one behind "Show more options" and Shift+F10.
//!
//! It is the item's own IContextMenu, drawn by the Shell itself, so every handler registered on
//! this PC — archivers, editors, converters, Defender — appears in it, fills its own submenus
//! and runs through exactly the verb Explorer would run. The Shell's menu loop is modal to the
//! thread that shows it, so it runs on a thread of its own and the window keeps drawing.

use crate::shell::windows_error;
use windows::Win32::Foundation::{ERROR_BUSY, ERROR_CAN_NOT_COMPLETE};
mod attached;
mod model;
pub(crate) use attached::choose;
pub(crate) use model::{Mark, Model, Row};
use std::{
    cell::RefCell,
    mem::size_of,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    thread,
};

use gpui::{Pixels, Point, px};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Shell::{
                CMF_EXPLORE, CMF_EXTENDEDVERBS, CMF_NORMAL, CMIC_MASK_PTINVOKE,
                CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, IContextMenu, IContextMenu2,
                IContextMenu3, IShellFolder, SHBindToParent,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, GetForegroundWindow, IsWindow,
                PostMessageW, RegisterClassW, SW_SHOWNOACTIVATE, SW_SHOWNORMAL,
                SetForegroundWindow, ShowWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
                WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WM_NULL, WNDCLASSW,
                WS_EX_TOOLWINDOW, WS_POPUP,
            },
        },
    },
    core::{Interface as _, PCSTR, PCWSTR, w},
};

/// The Shell reads the command as its own number rather than a name (CMIC_MASK_UNICODE).
const CMIC_MASK_UNICODE: u32 = 0x4000;

/// The Shell numbers the menu's commands from one; an offset of zero is its first command.
const FIRST_COMMAND: u32 = 1;
const LAST_COMMAND: u32 = 0x7fff;

thread_local! {
    /// The item's menu of this thread, which the window procedure hands the Shell's requests
    /// for its own submenus and its own drawing.
    static CONTEXT: RefCell<Option<IContextMenu2>> = const { RefCell::new(None) };
}

/// One Shell menu at a time: a second would stack under the first, on a thread of its own.
static OPEN: AtomicBool = AtomicBool::new(false);

/// What the classic menu is asked about: the items it was opened on, or the folder itself when
/// it was opened on empty space.
pub(crate) enum Target {
    Items(Vec<PathBuf>),
    Folder(PathBuf),
    View,
}

pub(crate) type Answer = futures_channel::oneshot::Receiver<Result<Option<usize>, String>>;

pub(crate) fn request(
    owner: isize,
    at: Point<Pixels>,
    scale: f32,
    target: Target,
    extended: bool,
    model: Model,
) -> Result<Answer, String> {
    let screen = unsafe { screen_point(owner, at, scale) };
    let parent = owner as usize;
    let was_foreground = unsafe { GetForegroundWindow() } == HWND(parent as *mut _);
    let slot = MenuSlot::acquire()?;
    let (send, receive) = futures_channel::oneshot::channel();
    thread::Builder::new()
        .name("classic-menu".into())
        .spawn(move || {
            let _running = crate::shell::running::Running::start();
            let result = crate::shell::Apartment::ole().and_then(|_apartment| {
                let items = matches!(target, Target::Items(_));
                let context = if matches!(target, Target::View) {
                    None
                } else {
                    match unsafe { context_for(&target) } {
                        Ok(handler) => Some(handler),
                        Err(_) if !items && !model.rows.is_empty() => None,
                        Err(err) => return Err(err),
                    }
                };
                let mut model = model;
                if let Target::Folder(path) = &target {
                    model.needless = crate::shell::archive::needless_row(path);
                }
                if let Some((link, rows)) = model.linked.take()
                    && crate::shell::shortcut::target(&link).is_some_and(|path| path.is_dir())
                {
                    model.rows.extend(rows);
                }
                track(
                    context,
                    HWND(parent as *mut _),
                    was_foreground,
                    screen,
                    extended,
                    items,
                    &model,
                )
            });
            drop(slot);
            if let Err(Err(error)) = send.send(result) {
                eprintln!("rsexplorer: {error}");
            }
        })
        .map_err(|error| error.to_string())?;
    Ok(receive)
}

pub(crate) fn open(
    owner: isize,
    at: Point<Pixels>,
    scale: f32,
    target: Target,
    extended: bool,
) -> Result<(), String> {
    request(owner, at, scale, target, extended, Model::default()).map(drop)
}

struct MenuSlot;
impl MenuSlot {
    fn acquire() -> Result<Self, String> {
        if OPEN.swap(true, Ordering::SeqCst) {
            Err(windows_error(
                ERROR_BUSY,
                "The classic menu is already open",
            ))
        } else {
            Ok(Self)
        }
    }
}
impl Drop for MenuSlot {
    fn drop(&mut self) {
        OPEN.store(false, Ordering::SeqCst);
    }
}

/// A virtual folder can create its own context object. Keep it on its owning STA.
pub(crate) fn show_context(
    owner: isize,
    at: Point<Pixels>,
    scale: f32,
    context: IContextMenu,
    extended: bool,
) -> Result<(), String> {
    let _slot = MenuSlot::acquire()?;
    let parent = HWND(owner as *mut _);
    track(
        Some(context),
        parent,
        unsafe { GetForegroundWindow() } == parent,
        unsafe { screen_point(owner, at, scale) },
        extended,
        true,
        &Model::default(),
    )
    .map(drop)
}

/// The point of the screen a point of the window sits on.
unsafe fn screen_point(owner: isize, at: Point<Pixels>, scale: f32) -> (i32, i32) {
    let mut point = POINT {
        x: (at.x / px(1.) * scale).round() as i32,
        y: (at.y / px(1.) * scale).round() as i32,
    };
    let _ =
        unsafe { windows::Win32::Graphics::Gdi::ClientToScreen(HWND(owner as *mut _), &mut point) };
    (point.x, point.y)
}

fn track(
    context: Option<IContextMenu>,
    parent: HWND,
    was_foreground: bool,
    at: (i32, i32),
    extended: bool,
    items: bool,
    model: &Model,
) -> Result<Option<usize>, String> {
    struct Owner(HWND);
    impl Drop for Owner {
        fn drop(&mut self) {
            CONTEXT.with(|slot| *slot.borrow_mut() = None);
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
    let owner = Owner(unsafe { owner_window(None, at)? });
    let _site = context
        .as_ref()
        .map(|handler| crate::shell::site::Lent::to(handler, parent));
    let mut menu = model::Popup::new()?;
    if let Some(handler) = &context {
        CONTEXT.with(|slot| *slot.borrow_mut() = handler.cast::<IContextMenu2>().ok());
        let mut flags = CMF_EXPLORE
            | if extended {
                CMF_EXTENDEDVERBS
            } else {
                CMF_NORMAL
            };
        if items && model.lookup("rename").is_some() {
            flags |= windows::Win32::UI::Shell::CMF_CANRENAME;
        }
        if unsafe { handler.QueryContextMenu(menu.0, 0, FIRST_COMMAND, LAST_COMMAND, flags) }
            .is_err()
        {
            if items || model.rows.is_empty() {
                return Err(windows_error(
                    ERROR_CAN_NOT_COMPLETE,
                    "The Shell could not build its menu",
                ));
            }
            menu = model::Popup::new()?;
        }
    }
    if let Some(label) = &model.needless {
        menu.leave_out(label);
    }
    menu.compose(model, context.as_ref(), items)?;
    menu.tidy();
    if menu.len() == 0 {
        return Err(String::new());
    }
    if !unsafe { IsWindow(Some(parent)).as_bool() }
        || was_foreground && unsafe { GetForegroundWindow() } != parent
    {
        return Ok(None);
    }
    let choice = track_popup(menu.0, owner.0, parent, at);
    if let Some(slot) = model.selection(context.as_ref(), choice) {
        return Ok(Some(slot));
    }
    if (FIRST_COMMAND..=LAST_COMMAND).contains(&choice)
        && let Some(handler) = context.as_ref()
    {
        crate::shell::capture::allow_operation("Shell context command")?;
        // What the command shows belongs to the window, not to the menu's own.
        unsafe { invoke(handler, parent, choice, at) }?;
    }
    Ok(None)
}

unsafe fn context_for(target: &Target) -> Result<IContextMenu, String> {
    match target {
        Target::Items(paths) => crate::shell::items::context(paths),
        Target::View => Err("The host supplies this entire menu.".into()),
        Target::Folder(path) => {
            let pidl = crate::shell::items::parse(path)?;
            let mut child = std::ptr::null_mut();
            let parent = unsafe { SHBindToParent::<IShellFolder>(pidl.0, Some(&mut child)) }
                .map_err(|error| error.to_string())?;
            // The folder's own menu is what the Shell shows on empty space: the view object of
            // the folder itself.
            let folder: IShellFolder =
                unsafe { parent.BindToObject(child, None) }.map_err(|error| error.to_string())?;
            unsafe { folder.CreateViewObject::<IContextMenu>(HWND::default()) }
                .map_err(|error| error.to_string())
        }
    }
}

/// User32 requires the tracking owner to be foreground for outside clicks to
/// dismiss a popup. A zero-sized tool window can own the loop on the Shell STA
/// without drawing a surface or adding a taskbar button.
fn track_popup(
    menu: windows::Win32::UI::WindowsAndMessaging::HMENU,
    proxy: HWND,
    parent: HWND,
    at: (i32, i32),
) -> u32 {
    unsafe {
        if GetForegroundWindow() == parent {
            let _ = ShowWindow(proxy, SW_SHOWNOACTIVATE);
            if !SetForegroundWindow(proxy).as_bool() {
                return 0;
            }
        }
        let choice = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            at.0,
            at.1,
            None,
            proxy,
            None,
        );
        // Let User32 finish processing the modal loop. Only return focus if
        // the user has not already switched to another window.
        let _ = PostMessageW(Some(proxy), WM_NULL, WPARAM(0), LPARAM(0));
        if GetForegroundWindow() == proxy && IsWindow(Some(parent)).as_bool() {
            let _ = SetForegroundWindow(parent);
        }
        choice.0 as u32
    }
}

/// The proxy that receives the Shell's owner-draw and submenu messages.
unsafe fn owner_window(parent: Option<HWND>, at: (i32, i32)) -> Result<HWND, String> {
    let instance = unsafe { GetModuleHandleW(None) }.map_err(|error| error.to_string())?;
    let class = WNDCLASSW {
        lpfnWndProc: Some(classic_proc),
        hInstance: instance.into(),
        lpszClassName: w!("RSExplorerClassicMenu"),
        ..Default::default()
    };
    // The class is registered once per thread; a second registration fails and does not matter.
    unsafe { RegisterClassW(&class) };
    unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("RSExplorerClassicMenu"),
            w!(""),
            WS_POPUP,
            at.0,
            at.1,
            0,
            0,
            parent,
            None,
            Some(instance.into()),
            None,
        )
    }
    .map_err(|error| error.to_string())
}

/// The Shell asks its host for the submenus it fills as they open and for the items it draws
/// itself; those requests come to the menu's window procedure.
unsafe extern "system" fn classic_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if attached::dispatch(window, message) {
        return LRESULT(0);
    }
    if matches!(
        message,
        WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR
    ) && let Some(context) = CONTEXT.with(|slot| slot.borrow().clone())
    {
        let mut answer = LRESULT(0);
        if let Ok(third) = context.cast::<IContextMenu3>()
            && unsafe { third.HandleMenuMsg2(message, wparam, lparam, Some(&mut answer)) }.is_ok()
        {
            return answer;
        }
        if unsafe { context.HandleMenuMsg(message, wparam, lparam) }.is_ok() {
            return LRESULT(0);
        }
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// Runs the command Explorer's menu would have run for the same choice.
unsafe fn invoke(
    context: &IContextMenu,
    window: HWND,
    command: u32,
    at: (i32, i32),
) -> Result<(), String> {
    let offset = command - FIRST_COMMAND;
    let mut info = CMINVOKECOMMANDINFOEX {
        cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        // The Shell reads the command as the number it made up, not as a name.
        lpVerb: PCSTR(offset as usize as *const u8),
        lpVerbW: PCWSTR(offset as usize as *const u16),
        fMask: CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE,
        hwnd: window,
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    info.ptInvoke = POINT { x: at.0, y: at.1 };
    unsafe {
        context.InvokeCommand(&info as *const CMINVOKECOMMANDINFOEX as *const CMINVOKECOMMANDINFO)
    }
    .map_err(|error| error.to_string())
}
