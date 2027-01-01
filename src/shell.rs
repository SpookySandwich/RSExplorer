use crate::locale::{Text, tr};
use crate::log;
use windows::Win32::Foundation::{
    ERROR_BAD_DEVICE, ERROR_BAD_PATHNAME, ERROR_FILE_NOT_FOUND, ERROR_INVALID_DATA,
    ERROR_NOT_SUPPORTED, WIN32_ERROR,
};
pub(crate) mod address;
pub(crate) mod ai_actions;
pub(crate) mod archive;
pub(crate) mod artwork;
pub(crate) mod capture;
pub(crate) mod columns;
pub(crate) mod confirm;
pub(crate) mod content;
pub(crate) mod create;
pub(crate) mod drag;
pub(crate) mod drives;
pub(crate) mod facts;
pub(crate) mod filter;
mod mutation;
pub(crate) mod preview;
mod quiet;
pub(crate) mod running;
pub(crate) mod search_service;
pub(crate) mod shortcut;
pub(crate) mod site;
pub(crate) mod strings;
pub(crate) mod types;

pub(crate) fn windows_directory() -> std::io::Result<std::path::PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows::Win32::System::SystemInformation::GetWindowsDirectoryW;

    let mut buf = [0u16; 32768];
    let n = unsafe { GetWindowsDirectoryW(Some(&mut buf)) } as usize;
    if n == 0 || n >= buf.len() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(OsString::from_wide(&buf[..n]).into())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TransferMode {
    Copy,
    Move,
    Link,
    /// Starts the program that is the destination with the files.
    Open,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Disposal {
    Recycle,
    Permanent,
}
pub(crate) mod commands;
pub(crate) mod extensions;
pub(crate) mod folder;
pub(crate) mod home;
pub(crate) mod items;
pub(crate) mod kind;
pub(crate) mod labels;
pub(crate) mod pins;
pub(crate) mod properties;
pub(crate) mod query;
pub(crate) mod rights;
pub(crate) mod view_settings;

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr;
use std::slice;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{
    E_ABORT, ERROR_ACCESS_DENIED, ERROR_CANCELLED, ERROR_REQUEST_ABORTED, GlobalFree, HANDLE,
    HGLOBAL, HWND,
};
use windows::Win32::Globalization::{CP_ACP, MB_ERR_INVALID_CHARS, MultiByteToWideChar};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM,
    STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE, OleGetClipboard,
    OleInitialize, OleUninitialize,
};
use windows::Win32::UI::Shell::{
    CFSTR_FILENAMEA, CFSTR_FILENAMEW, CFSTR_PASTESUCCEEDED, CFSTR_PERFORMEDDROPEFFECT,
    CFSTR_PREFERREDDROPEFFECT, CFSTR_SHELLIDLIST, COPYENGINE_E_CANCELLED,
    COPYENGINE_E_USER_CANCELLED, DROPFILES, FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NOCONFIRMMKDIR,
    FOF_RENAMEONCOLLISION, FOF_WANTNUKEWARNING, FOFX_ADDUNDORECORD, FOFX_PRESERVEFILEEXTENSIONS,
    FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IShellItem, IShellItemArray,
    SEE_MASK_NOASYNC, SHCreateItemFromParsingName, SHCreateShellItemArrayFromDataObject,
    SHELLEXECUTEINFOW, SICHINT_CANONICAL, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, HWND_MESSAGE, IsWindow, SW_SHOWNORMAL, WINDOW_EX_STYLE,
    WINDOW_STYLE,
};
use windows::core::{Error, PCWSTR, w};

#[derive(Debug)]
pub enum Request {
    Open(Vec<PathBuf>),
    Archive {
        items: Vec<archive::Item>,
        action: archive::Action,
    },
    Rename {
        paths: Vec<PathBuf>,
        name: String,
    },
    /// Explorer's New: an item of one of the types the Shell registers, made in place.
    NewItem {
        parent: PathBuf,
        kind: NewType,
    },
    CopyToClipboard(Vec<PathBuf>),
    CutToClipboard(Vec<PathBuf>),
    PasteInto(PathBuf),
    /// Explorer's Paste shortcut: a link to everything on the clipboard.
    PasteLinks(PathBuf),
    Transfer {
        paths: Vec<PathBuf>,
        destination: PathBuf,
        mode: TransferMode,
    },
    Delete(Vec<PathBuf>, Disposal),
}

/// Runs on a background thread. An empty error message indicates cancellation.
pub(crate) fn execute(request: Request, owner_hwnd: Option<isize>) -> Result<Vec<PathBuf>, String> {
    log::timed(&log::name(&request), || run(request, owner_hwnd))
}

fn run(request: Request, owner_hwnd: Option<isize>) -> Result<Vec<PathBuf>, String> {
    let owner = owner_hwnd
        .map(|handle| HWND(handle as *mut _))
        .filter(|handle| unsafe { IsWindow(Some(*handle)).as_bool() });
    capture::allow_operation("File operation")?;
    let _running = running::Running::start();
    let _apartment = Apartment::ole()?;
    // The preview pane may be showing one of these. Its handler lets go first.
    if let Request::Rename { paths, .. }
    | Request::Delete(paths, _)
    | Request::Transfer {
        paths,
        mode: TransferMode::Move,
        ..
    } = &request
    {
        preview::client::release(paths);
    }
    match request {
        Request::Open(paths) => open_files(paths, owner),
        Request::Archive { items, action } => action.execute(&items, owner),
        Request::Rename { paths, name } => {
            require_items(&paths)?;
            if let [path] = paths.as_slice()
                && items::name(path).is_some()
            {
                return Ok(items::rename(path, &name, owner)?.into_iter().collect());
            }
            if let [path] = paths.as_slice() {
                return rename_item(path, &name, owner).map(|path| path.into_iter().collect());
            }
            // Give the whole selection to Windows. It can resolve collisions as
            // it goes, preserve individual extensions and record a single Undo.
            let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
            let renamed = mutation::Created::default();
            let items = items::array(&paths)?;
            let operation = file_operation(
                owner,
                FOF_RENAMEONCOLLISION
                    | FOFX_PRESERVEFILEEXTENSIONS
                    | quiet::when(quiet::leaves(&paths)),
            )?;
            unsafe { operation.RenameItems(&items, PCWSTR(wide.as_ptr())) }
                .map_err(|err| shell_error("Could not queue the renames", err))?;
            let cookie = unsafe { operation.Advise(&renamed.sink()) }
                .map_err(|err| shell_error("Could not observe the renames", err))?;
            let result = perform(&operation, "Could not rename the selected items");
            let _ = unsafe { operation.Unadvise(cookie) };
            result?;
            return Ok(renamed.take());
        }
        Request::NewItem { parent, kind } => {
            return create::item(&parent, &kind, owner).map(|path| path.into_iter().collect());
        }
        Request::CopyToClipboard(paths) => publish_clipboard(&paths, Transfer::Copy, owner),
        Request::CutToClipboard(paths) => publish_clipboard(&paths, Transfer::Move, owner),
        Request::PasteInto(destination) => {
            let clipboard = read_clipboard()?;
            if matches!(clipboard.transfer, Transfer::Move) {
                preview::client::release(&items::file_paths(&clipboard.items));
            }
            let sources = parsing_paths(&clipboard.items);
            let created = if archive::needs_drop(&sources, &destination) {
                let sequence = clipboard.sequence;
                let data = move || {
                    current_ole_clipboard(sequence).ok_or_else(|| {
                        windows_error(ERROR_INVALID_DATA, "The clipboard has changed")
                    })
                };
                archive::drop_into(data, &sources, &destination, clipboard.transfer, owner)?
            } else {
                transfer_files(&clipboard.items, &destination, clipboard.transfer, owner)?
            };
            clipboard.finish();
            return Ok(created);
        }
        Request::PasteLinks(destination) => {
            let clipboard = read_clipboard()?;
            return shortcut::create(&items::file_paths(&clipboard.items), &destination);
        }
        Request::Transfer {
            paths,
            destination,
            mode,
        } => {
            let transfer = match mode {
                TransferMode::Copy => Transfer::Copy,
                TransferMode::Move => Transfer::Move,
                TransferMode::Link => return shortcut::create(&paths, &destination),
                TransferMode::Open => {
                    return drag::open_with(paths, destination, owner).map(|()| Vec::new());
                }
            };
            if archive::needs_drop(&paths, &destination) {
                let given = paths.clone();
                let data = move || items::data(&given);
                return archive::drop_into(data, &paths, &destination, transfer, owner);
            }
            let items = shell_items(&paths)?;
            return transfer_files(&items, &destination, transfer, owner);
        }
        Request::Delete(paths, mode) => {
            let items = shell_items(&paths)?;
            let quiet = quiet::when(quiet::leaves(&paths));
            let operation = match mode {
                Disposal::Recycle => {
                    file_operation(owner, FOFX_RECYCLEONDELETE | FOF_WANTNUKEWARNING | quiet)?
                }
                // Let Windows show its own permanent deletion confirmation.
                // Omitting both Undo flags is necessary for Shift+Delete.
                Disposal::Permanent => configured_operation(owner, FOF_WANTNUKEWARNING | quiet)?,
            };
            for item in items {
                unsafe { operation.DeleteItem(&item, None) }
                    .map_err(|err| shell_error("Could not queue the item for deletion", err))?;
            }
            perform(
                &operation,
                match mode {
                    Disposal::Recycle => "Could not move the selected items to the Recycle Bin",
                    Disposal::Permanent => "Could not delete the selected items",
                },
            )
        }
    }?;
    Ok(Vec::new())
}

/// Renames an item the way Explorer's list does, by handing its folder the new name. The folder
/// asks about a changed extension or a name that is taken, and says what is wrong with one
/// Windows refuses, over the window. Returns where the item is now.
fn rename_item(path: &Path, name: &str, owner: Option<HWND>) -> Result<Option<PathBuf>, String> {
    use windows::Win32::UI::Shell::{
        IShellFolder, SHBindToParent, SHCreateItemWithParent, SHGDN_FORPARSING, SHGDN_INFOLDER,
        SHGDNF,
    };
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let Some(owner) = owner else {
        // Nobody can be asked. Tests rename their own files this way, and leave no undo record.
        let renamed = mutation::Created::default();
        let operation = file_operation(None, FILEOPERATION_FLAGS::default())?;
        unsafe { operation.RenameItem(&shell_item(path)?, PCWSTR(wide.as_ptr()), &renamed.sink()) }
            .map_err(|err| shell_error("Could not queue the rename", err))?;
        perform(&operation, "Could not rename the item")?;
        return Ok(renamed.path());
    };
    let id = items::parse(path)?;
    let mut child = ptr::null_mut();
    let folder: IShellFolder = unsafe { SHBindToParent(id.0, Some(&mut child)) }
        .map_err(|err| shell_error("Could not access the folder", err))?;
    let mut renamed = ptr::null_mut();
    unsafe {
        folder.SetNameOf(
            Some(owner),
            child,
            PCWSTR(wide.as_ptr()),
            // The name is whole. Windows must not add an extension it hides.
            SHGDNF(SHGDN_INFOLDER.0 | SHGDN_FORPARSING.0),
            Some(&mut renamed),
        )
    }
    // The folder has already said what is wrong, over the window it was given.
    .map_err(|err| {
        crate::log::line(format_args!("Could not rename the item: {err}"));
        String::new()
    })?;
    let renamed = items::Pidl(renamed);
    if renamed.0.is_null() {
        return Ok(None);
    }
    let item: IShellItem = unsafe { SHCreateItemWithParent(None, &folder, renamed.0) }
        .map_err(|err| shell_error("Could not find the renamed item", err))?;
    Ok(folder::filesystem_path(&item))
}

/// An apartment is thread-affine. Every successful initialization, including
/// S_FALSE when nested, must be balanced after the last COM object is released.
pub(crate) struct Apartment {
    ole: bool,
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
}

/// COM ends with the last apartment of the process. Whatever another thread begins just then fails, and Windows' own
/// code for synced folders ends the process over it. So COM is kept from the first apartment on.
fn keep_com() {
    static KEPT: std::sync::Once = std::sync::Once::new();
    KEPT.call_once(|| {
        let _ = unsafe { windows::Win32::System::Com::CoIncrementMTAUsage() };
    });
}

impl Apartment {
    pub(crate) fn initialize() -> Result<Self, String> {
        use windows::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx,
        };
        keep_com();
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
            .ok()
            .map_err(|err| shell_error("Could not initialize the Windows Shell apartment", err))?;
        Ok(Self {
            ole: false,
            _thread: std::marker::PhantomData,
        })
    }

    pub(crate) fn ole() -> Result<Self, String> {
        keep_com();
        unsafe { OleInitialize(None) }
            .map_err(|err| shell_error("Could not initialize OLE", err))?;
        Ok(Self {
            ole: true,
            _thread: std::marker::PhantomData,
        })
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.ole {
            unsafe { OleUninitialize() };
        } else {
            unsafe { windows::Win32::System::Com::CoUninitialize() };
        }
    }
}

// Directly opened programs can look up files relative to their working
// directory. Leave shortcuts' Start in settings and document handlers to Windows.
fn program_directory(path: &Path) -> Option<&Path> {
    let extension = path.extension()?;
    if ["exe", "com", "bat", "cmd"]
        .iter()
        .any(|ext| extension.eq_ignore_ascii_case(ext))
    {
        path.parent()
    } else {
        None
    }
}

fn open_files(paths: Vec<PathBuf>, owner: Option<HWND>) -> Result<(), String> {
    require_items(&paths)?;
    match paths.as_slice() {
        [path] => open(path, owner),
        _ => items::open_selection(paths, owner),
    }
}

fn open(path: &Path, owner: Option<HWND>) -> Result<(), String> {
    let directory = program_directory(path).map(shell_path).transpose()?;
    let path = shell_path(path)?;
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // The worker may exit as soon as the Shell returns.
        fMask: SEE_MASK_NOASYNC,
        hwnd: owner.unwrap_or_default(),
        lpFile: PCWSTR(path.as_ptr()),
        lpDirectory: directory
            .as_ref()
            .map_or(PCWSTR::null(), |dir| PCWSTR(dir.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(|err| shell_error("Could not open the item", err))
}

pub(crate) fn shell_path(path: &Path) -> Result<Vec<u16>, String> {
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    if !path.is_absolute() || wide[..wide.len() - 1].contains(&0) {
        return Err(windows_error(
            ERROR_BAD_PATHNAME,
            "Invalid absolute file path",
        ));
    }
    let unsupported = || {
        windows_error(
            ERROR_BAD_PATHNAME,
            "The Windows Shell cannot safely use this path",
        )
    };
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Err(unsupported());
    };
    let verbatim = prefix.kind().is_verbatim();
    for component in components {
        match component {
            Component::Normal(name) if !shell_name_is_literal(name) => return Err(unsupported()),
            Component::CurDir | Component::ParentDir if verbatim => return Err(unsupported()),
            _ => {}
        }
    }

    // The Shell parser rejects verbatim drive and UNC syntax. Strip only the prefixes
    // whose ordinary spelling identifies the same item without name normalization.
    let separator = b'\\' as u16;
    match prefix.kind() {
        Prefix::VerbatimDisk(_) if !wide[6..].windows(2).any(|pair| pair == [separator; 2]) => {
            drop(wide.drain(..4));
        }
        Prefix::VerbatimUNC(server, share)
            if shell_name_is_literal(server)
                && shell_name_is_literal(share)
                && !wide[8..].windows(2).any(|pair| pair == [separator; 2]) =>
        {
            drop(wide.splice(..8, [separator; 2]));
        }
        Prefix::Verbatim(_)
        | Prefix::VerbatimDisk(_)
        | Prefix::VerbatimUNC(..)
        | Prefix::DeviceNS(_) => {
            return Err(unsupported());
        }
        _ => {}
    }
    Ok(wide)
}

pub(crate) fn shell_name_is_literal(name: &OsStr) -> bool {
    // Lossy conversion is only for validation. The Shell receives the original UTF-16.
    let name = name.to_string_lossy();
    !invalid_name(&name) && !reserved_name(&name)
}

/// The characters no file name can have.
pub(crate) fn refused_in_names(ch: char) -> bool {
    ch <= '\u{1f}' || "<>:\"/\\|?*".contains(ch)
}

fn invalid_name(name: &str) -> bool {
    name.is_empty() || name.ends_with([' ', '.']) || name.chars().any(refused_in_names)
}

fn reserved_name(name: &str) -> bool {
    // Windows 11 keeps the bare names only. "con.txt" is a file like any other.
    let stem = name.trim_end_matches(' ');
    ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device))
        || stem.get(..3).is_some_and(|prefix| {
            (prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT"))
                && matches!(
                    &stem[3..],
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
        })
}

fn item_name(name: &str) -> Result<Vec<u16>, String> {
    validate_name(name)?;
    Ok(name.encode_utf16().chain([0]).collect())
}

pub(crate) fn validate_name(name: &str) -> Result<(), String> {
    if invalid_name(name) {
        return Err(tr(Text::InvalidName).into());
    }
    if reserved_name(name) {
        return Err(windows_error(
            ERROR_BAD_DEVICE,
            "That name is reserved by Windows",
        ));
    }
    Ok(())
}

fn require_items(paths: &[PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Err(windows_error(
            ERROR_FILE_NOT_FOUND,
            "Select at least one file or folder",
        ));
    }
    Ok(())
}

/// Asks Windows about several things at once, and gives the answers in their order. A sync
/// provider takes several milliseconds for each of its folders, but not longer for four.
pub(crate) fn several<T: Sync, R: Send>(things: &[T], ask: impl Fn(&T) -> R + Sync) -> Vec<R> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    const AT_ONCE: usize = 4;
    let next = AtomicUsize::new(0);
    let work = || {
        std::iter::from_fn(|| {
            let index = next.fetch_add(1, Ordering::Relaxed);
            Some((index, ask(things.get(index)?)))
        })
        .collect::<Vec<_>>()
    };
    let mut answers = std::thread::scope(|scope| {
        let others: Vec<_> = (1..things.len().min(AT_ONCE))
            .filter_map(|_| {
                std::thread::Builder::new()
                    .name("rsexplorer-shell".into())
                    .spawn_scoped(scope, || {
                        let _apartment = Apartment::ole();
                        work()
                    })
                    .ok()
            })
            .collect();
        let mut answers = work();
        for other in others {
            match other.join() {
                Ok(more) => answers.extend(more),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        answers
    });
    answers.sort_unstable_by_key(|(index, _)| *index);
    answers.into_iter().map(|(_, answer)| answer).collect()
}

pub(crate) fn shell_item(path: &Path) -> Result<IShellItem, String> {
    let wide = shell_path(path)?;
    unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }
        .map_err(|err| shell_error("Could not access", err))
}

/// The full names the Shell has for items, in files or in archives.
fn parsing_paths(items: &[IShellItem]) -> Vec<PathBuf> {
    use windows::Win32::{System::Com::CoTaskMemFree, UI::Shell::SIGDN_DESKTOPABSOLUTEPARSING};
    items
        .iter()
        .filter_map(|item| {
            let name = unsafe { item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING) }.ok()?;
            let path = PathBuf::from(OsString::from_wide(unsafe { name.as_wide() }));
            unsafe { CoTaskMemFree(Some(name.0.cast())) };
            Some(path)
        })
        .collect()
}

fn shell_items(paths: &[PathBuf]) -> Result<Vec<IShellItem>, String> {
    require_items(paths)?;
    paths.iter().map(|path| shell_item(path)).collect()
}

fn file_operation(
    owner: Option<HWND>,
    flags: FILEOPERATION_FLAGS,
) -> Result<IFileOperation, String> {
    // Disposable fixture operations must keep the user's global undo stack intact.
    let flags = if cfg!(test) {
        flags
    } else {
        flags | FOF_ALLOWUNDO | FOFX_ADDUNDORECORD
    };
    configured_operation(owner, flags)
}

fn configured_operation(
    owner: Option<HWND>,
    flags: FILEOPERATION_FLAGS,
) -> Result<IFileOperation, String> {
    let operation: IFileOperation =
        unsafe { CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER) }
            .map_err(|err| shell_error("Could not start a Windows file operation", err))?;
    if let Some(owner) = owner {
        unsafe { operation.SetOwnerWindow(owner) }
            .map_err(|err| shell_error("Could not set the owner for the file operation", err))?;
    }
    // Leave collision, confirmation, and error dialogs under Shell control.
    let flags = flags | FOF_NOCONFIRMMKDIR;
    unsafe { operation.SetOperationFlags(flags) }
        .map_err(|err| shell_error("Could not configure the file operation", err))?;
    Ok(operation)
}

fn perform(operation: &IFileOperation, context: &str) -> Result<(), String> {
    let result = unsafe { operation.PerformOperations() };
    let aborted = unsafe { operation.GetAnyOperationsAborted() };
    result.map_err(|err| shell_error(context, err))?;
    if aborted
        .map_err(|err| shell_error("Could not check the result of the file operation", err))?
        .as_bool()
    {
        return Err(String::new());
    }
    Ok(())
}

/// Windows' own words for an error, as Explorer shows them.
pub(crate) fn message(error: &Error) -> String {
    let words = error.message();
    if words.is_empty() {
        format!("{:#010x}", error.code().0)
    } else {
        words
    }
}

/// The same for an error of the standard library, which would add the number to them.
pub(crate) fn io_message(error: &std::io::Error) -> String {
    match error.raw_os_error() {
        Some(code) => message(&WIN32_ERROR(code as u32).to_hresult().into()),
        None => error.to_string(),
    }
}

/// A problem RSExplorer found by itself, in the words Windows has for it. `detail` is for
/// whoever reads the output, not for the window.
pub(crate) fn windows_error(code: WIN32_ERROR, detail: &str) -> String {
    crate::log::line(detail);
    message(&code.to_hresult().into())
}

/// What a failed step tells the user: the error alone. `context` says which step it was in
/// the output.
pub(crate) fn failed(context: &str, error: impl std::fmt::Display) -> String {
    crate::log::line(format_args!("{context}: {error}"));
    error.to_string()
}

fn shell_error(context: &str, error: Error) -> String {
    let code = error.code();
    if [
        ERROR_CANCELLED.to_hresult(),
        ERROR_REQUEST_ABORTED.to_hresult(),
        E_ABORT,
        COPYENGINE_E_USER_CANCELLED,
        COPYENGINE_E_CANCELLED,
    ]
    .contains(&code)
    {
        return String::new();
    }
    failed(context, message(&error))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Transfer {
    Copy,
    Move,
}

impl Transfer {
    fn preferred_effect(self) -> u32 {
        match self {
            // Explorer offers to paste a shortcut only where the copy allows one.
            Self::Copy => (DROPEFFECT_COPY | DROPEFFECT_LINK).0,
            Self::Move => DROPEFFECT_MOVE.0,
        }
    }
}

fn transfer_files(
    sources: &[IShellItem],
    destination: &Path,
    transfer: Transfer,
    owner: Option<HWND>,
) -> Result<Vec<PathBuf>, String> {
    let folder = destination;
    let destination = shell_item(folder)?;
    let mut items = Vec::with_capacity(sources.len());
    let mut duplicates = Vec::new();
    for item in sources {
        let comparison = unsafe {
            item.GetParent()
                .and_then(|parent| parent.Compare(&destination, SICHINT_CANONICAL.0 as u32))
        };
        let same_folder = match comparison {
            Ok(order) => order == 0,
            Err(err) if transfer == Transfer::Copy => {
                return Err(shell_error(
                    "Could not compare the source and destination folders",
                    err,
                ));
            }
            Err(_) => false,
        };
        match (transfer, same_folder) {
            (Transfer::Copy, true) => duplicates.push(item),
            (Transfer::Move, true) => {}
            (_, false) => items.push(item),
        }
    }
    // A paste from search results can contain siblings of the destination's
    // existing items and files from other folders at once. Let Windows number
    // duplicates first, keeping normal conflict prompts for incoming items.
    let created = mutation::Created::default();
    let quiet = |items: &[&IShellItem], beside| {
        let paths: Option<Vec<_>> = items
            .iter()
            .map(|item| folder::filesystem_path(item))
            .collect();
        quiet::when(paths.is_some_and(|paths| quiet::transfers(&paths, folder, transfer, beside)))
    };
    perform_transfer(
        &duplicates,
        &destination,
        Transfer::Copy,
        owner,
        FOF_RENAMEONCOLLISION | FOFX_PRESERVEFILEEXTENSIONS | quiet(&duplicates, true),
        &created,
    )?;
    perform_transfer(
        &items,
        &destination,
        transfer,
        owner,
        quiet(&items, false),
        &created,
    )?;
    Ok(created.take())
}

fn perform_transfer(
    items: &[&IShellItem],
    destination: &IShellItem,
    transfer: Transfer,
    owner: Option<HWND>,
    flags: FILEOPERATION_FLAGS,
    created: &mutation::Created,
) -> Result<(), String> {
    if items.is_empty() {
        return Ok(());
    }
    let operation = file_operation(owner, flags)?;
    let sink = created.for_transfer(destination);
    for &item in items {
        let result = unsafe {
            match transfer {
                Transfer::Copy => operation.CopyItem(item, destination, PCWSTR::null(), &sink),
                Transfer::Move => operation.MoveItem(item, destination, PCWSTR::null(), &sink),
            }
        };
        result.map_err(|err| shell_error("Could not queue an item for transfer", err))?;
    }
    perform(&operation, "Could not transfer the selected items")
}

struct Clipboard;

impl Clipboard {
    fn open(owner: Option<HWND>) -> windows::core::Result<Self> {
        for _ in 0..5 {
            match unsafe { OpenClipboard(owner) } {
                Ok(()) => return Ok(Self),
                Err(err) if err.code() == ERROR_ACCESS_DENIED.to_hresult() => {
                    thread::sleep(Duration::from_millis(15));
                }
                Err(err) => return Err(err),
            }
        }
        unsafe { OpenClipboard(owner) }?;
        Ok(Self)
    }

    fn read<T>(&self, format: u32, parse: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
        let handle = HGLOBAL(unsafe { GetClipboardData(format) }.ok()?.0);
        let len = unsafe { GlobalSize(handle) };
        if len == 0 || len > isize::MAX as usize {
            return None;
        }
        let lock = GlobalLockGuard::new(handle).ok()?;
        // The open clipboard keeps this handle valid through parsing and unlock.
        parse(unsafe { slice::from_raw_parts(lock.ptr, len) })
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

struct ClipboardWindow(HWND);

impl ClipboardWindow {
    fn create() -> windows::core::Result<Self> {
        // EmptyClipboard needs a non-null owner before SetClipboardData can publish formats.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                PCWSTR::null(),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }?;
        Ok(Self(window))
    }
}

impl Drop for ClipboardWindow {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

struct GlobalBlock(HGLOBAL);

impl GlobalBlock {
    fn from_bytes(bytes: &[u8]) -> windows::core::Result<Self> {
        let block = Self(unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len()) }?);
        let lock = GlobalLockGuard::new(block.0)?;
        // The allocation is at least bytes.len() bytes, and is not yet shared.
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), lock.ptr, bytes.len()) };
        drop(lock);
        Ok(block)
    }

    fn publish(self, format: u32) -> windows::core::Result<()> {
        unsafe { SetClipboardData(format, Some(HANDLE(self.0.0))) }?;
        // Windows owns and frees the block after a successful SetClipboardData.
        std::mem::forget(self);
        Ok(())
    }
}

impl Drop for GlobalBlock {
    fn drop(&mut self) {
        let _ = unsafe { GlobalFree(Some(self.0)) };
    }
}

struct GlobalLockGuard {
    handle: HGLOBAL,
    ptr: *mut u8,
}

impl GlobalLockGuard {
    fn new(handle: HGLOBAL) -> windows::core::Result<Self> {
        let ptr = unsafe { GlobalLock(handle) }.cast::<u8>();
        if ptr.is_null() {
            return Err(Error::from_thread());
        }
        Ok(Self { handle, ptr })
    }
}

impl Drop for GlobalLockGuard {
    fn drop(&mut self) {
        let _ = unsafe { GlobalUnlock(self.handle) };
    }
}

const DROP_HEADER_SIZE: usize = size_of::<DROPFILES>();
const DROP_WIDE_OFFSET: usize = std::mem::offset_of!(DROPFILES, fWide);
/// True when the clipboard holds files, which is exactly when Explorer enables Paste.
pub(crate) fn clipboard_has_files() -> bool {
    use windows::Win32::System::DataExchange::IsClipboardFormatAvailable;

    unsafe { IsClipboardFormatAvailable(CF_HDROP.0 as u32) }.is_ok()
        || clipboard_format(CFSTR_SHELLIDLIST)
            .is_ok_and(|format| unsafe { IsClipboardFormatAvailable(format) }.is_ok())
}

/// Changes whenever something is put on the clipboard.
pub(crate) fn clipboard_sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

/// Whether Explorer has Paste shortcut for the files on the clipboard. It has for a copy and not
/// for what was cut. None while another program has the clipboard or does not answer.
pub(crate) fn clipboard_takes_links() -> Option<bool> {
    use windows::Win32::{
        System::DataExchange::GetClipboardOwner, UI::WindowsAndMessaging::IsHungAppWindow,
    };
    let format = clipboard_format(CFSTR_PREFERREDDROPEFFECT).ok()?;
    if unsafe { GetClipboardOwner().is_ok_and(|owner| IsHungAppWindow(owner).as_bool()) } {
        return None;
    }
    unsafe { OpenClipboard(None) }.ok()?;
    let effect = Clipboard.read(format, |bytes| read_dword(bytes, 0));
    Some(effect.is_none_or(|effect| effect & DROPEFFECT_LINK.0 != 0))
}

const HDROP_FORMAT: u32 = CF_HDROP.0 as u32;

fn encode_hdrop(paths: &[PathBuf]) -> Result<Vec<u8>, String> {
    require_items(paths)?;
    let mut bytes = vec![0; DROP_HEADER_SIZE];
    bytes[..4].copy_from_slice(&(DROP_HEADER_SIZE as u32).to_le_bytes());
    bytes[DROP_WIDE_OFFSET..DROP_WIDE_OFFSET + 4].copy_from_slice(&1u32.to_le_bytes());
    for path in paths {
        for unit in shell_path(path)? {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    Ok(bytes)
}

fn clipboard_format(name: PCWSTR) -> windows::core::Result<u32> {
    let format = unsafe { RegisterClipboardFormatW(name) };
    if format == 0 {
        return Err(Error::from_thread());
    }
    Ok(format)
}

fn publish_clipboard(
    paths: &[PathBuf],
    transfer: Transfer,
    owner: Option<HWND>,
) -> Result<(), String> {
    let bytes = encode_hdrop(paths)?;
    let effect = transfer.preferred_effect().to_le_bytes();
    // Explorer makes shortcuts only to items in the Shell's own list, and some programs only
    // read the name of the first one.
    let named = |data: &IDataObject, name| {
        let format = clipboard_format(name).ok()?;
        Some((format, archive::rendered(data, format).ok()?))
    };
    let shell: Vec<_> = items::data(paths)
        .map(|data| {
            [CFSTR_SHELLIDLIST, CFSTR_FILENAMEW, CFSTR_FILENAMEA]
                .into_iter()
                .filter_map(|name| named(&data, name))
                .collect()
        })
        .unwrap_or_default();
    let publish = || {
        let effect_format = clipboard_format(CFSTR_PREFERREDDROPEFFECT)?;
        let mut formats: Vec<(u32, &[u8])> = vec![(HDROP_FORMAT, &bytes), (effect_format, &effect)];
        formats.extend(
            shell
                .iter()
                .map(|(format, bytes)| (*format, bytes.as_slice())),
        );
        publish_clipboard_formats(&formats, owner)
    };
    publish().map_err(|err| shell_error("Could not put the selected items on the clipboard", err))
}

pub(crate) fn publish_clipboard_format(
    format: u32,
    bytes: &[u8],
    owner: Option<HWND>,
) -> windows::core::Result<()> {
    publish_clipboard_formats(&[(format, bytes)], owner)
}

fn publish_clipboard_formats(
    formats: &[(u32, &[u8])],
    owner: Option<HWND>,
) -> windows::core::Result<()> {
    let blocks = formats
        .iter()
        .map(|&(format, bytes)| GlobalBlock::from_bytes(bytes).map(|block| (format, block)))
        .collect::<windows::core::Result<Vec<_>>>()?;
    let owner = owner.filter(|handle| unsafe { IsWindow(Some(*handle)).as_bool() });
    let fallback = if owner.is_none() {
        Some(ClipboardWindow::create()?)
    } else {
        None
    };
    let _clipboard = Clipboard::open(owner.or_else(|| fallback.as_ref().map(|window| window.0)))?;
    unsafe { EmptyClipboard() }?;
    for (format, block) in blocks {
        if let Err(err) = block.publish(format) {
            let _ = unsafe { EmptyClipboard() };
            return Err(err);
        }
    }
    // Immediate rendering lets the worker exit without leaving an OLE provider alive.
    Ok(())
}

fn parse_hdrop(bytes: &[u8]) -> Option<Vec<PathBuf>> {
    let offset = read_dword(bytes, 0)? as usize;
    let wide = read_dword(bytes, DROP_WIDE_OFFSET)? != 0;
    if offset < DROP_HEADER_SIZE {
        return None;
    }
    let names = bytes.get(offset..)?;
    if wide {
        if !offset.is_multiple_of(2) {
            return None;
        }
        let units = names
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
        parse_drop_names(units, |units| Some(OsString::from_wide(units)))
    } else {
        parse_drop_names(names.iter().copied(), ansi_name)
    }
}

fn parse_drop_names<T: Default + PartialEq>(
    units: impl Iterator<Item = T>,
    as_name: impl Fn(&[T]) -> Option<OsString>,
) -> Option<Vec<PathBuf>> {
    let mut paths = Vec::new();
    let mut name = Vec::new();
    for unit in units {
        if unit != T::default() {
            name.push(unit);
        } else if name.is_empty() {
            return (!paths.is_empty()).then_some(paths);
        } else {
            let path = PathBuf::from(as_name(&name)?);
            if !path.is_absolute() {
                return None;
            }
            paths.push(path);
            name.clear();
        }
    }
    // A valid list always ends with an extra NUL after the final file name.
    None
}

pub(crate) fn ansi_name(bytes: &[u8]) -> Option<OsString> {
    if bytes.len() > i32::MAX as usize {
        return None;
    }
    let len = unsafe { MultiByteToWideChar(CP_ACP, MB_ERR_INVALID_CHARS, bytes, None) };
    if len <= 0 {
        return None;
    }
    let mut wide = vec![0; len as usize];
    let written =
        unsafe { MultiByteToWideChar(CP_ACP, MB_ERR_INVALID_CHARS, bytes, Some(&mut wide)) };
    (written == len).then(|| OsString::from_wide(&wide))
}

fn read_dword(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

struct ClipboardTransfer {
    items: Vec<IShellItem>,
    transfer: Transfer,
    sequence: u32,
}

fn read_clipboard() -> Result<ClipboardTransfer, String> {
    let effect_format = clipboard_format(CFSTR_PREFERREDDROPEFFECT)
        .map_err(|err| shell_error("Could not read the clipboard format", err))?;
    let idlist_format = clipboard_format(CFSTR_SHELLIDLIST)
        .map_err(|err| shell_error("Could not read the clipboard format", err))?;
    let clipboard =
        Clipboard::open(None).map_err(|err| shell_error("Could not open the clipboard", err))?;
    let has_hdrop = unsafe { IsClipboardFormatAvailable(HDROP_FORMAT) }.is_ok();
    let has_shell_ids = unsafe { IsClipboardFormatAvailable(idlist_format) }.is_ok();
    let paths = if has_hdrop {
        clipboard.read(HDROP_FORMAT, parse_hdrop)
    } else {
        None
    };
    let effect = clipboard.read(effect_format, |bytes| read_dword(bytes, 0));
    let transfer = if effect == Some(DROPEFFECT_MOVE.0) {
        Transfer::Move
    } else {
        Transfer::Copy
    };
    // Delayed formats can change the sequence number as GetClipboardData renders them.
    let sequence = unsafe { GetClipboardSequenceNumber() };
    drop(clipboard);

    let items = match paths {
        Some(paths) => shell_items(&paths)?,
        None if has_shell_ids => {
            let source = current_ole_clipboard(sequence).ok_or_else(|| {
                windows_error(
                    ERROR_INVALID_DATA,
                    "Could not read the Shell items on the clipboard",
                )
            })?;
            shell_clipboard_items(&source, transfer)?
        }
        None if has_hdrop => {
            return Err(windows_error(
                ERROR_INVALID_DATA,
                "The clipboard contains an invalid file list",
            ));
        }
        None => return Err(String::new()),
    };
    Ok(ClipboardTransfer {
        items,
        transfer,
        sequence,
    })
}

fn shell_clipboard_items(
    source: &IDataObject,
    transfer: Transfer,
) -> Result<Vec<IShellItem>, String> {
    let read_error = |err| shell_error("Could not read the Shell items on the clipboard", err);
    let array: IShellItemArray =
        unsafe { SHCreateShellItemArrayFromDataObject(source) }.map_err(read_error)?;
    let count = unsafe { array.GetCount() }.map_err(read_error)?;
    if count == 0 {
        return Err(String::new());
    }
    let mut items = Vec::new();
    for index in 0..count {
        let item = unsafe { array.GetItemAt(index) }.map_err(read_error)?;
        match folder::filesystem_path(&item) {
            Some(path) => {
                shell_path(&path)?;
            }
            None => {
                // Virtual sources (e.g. a compressed folder) support IFileOperation
                // directly. The folder says whether one can be taken out of it.
                use windows::Win32::System::SystemServices::{
                    SFGAO_CANCOPY, SFGAO_CANDELETE, SFGAO_CANMOVE, SFGAO_FILESYSTEM,
                };
                let needed = match transfer {
                    Transfer::Move => SFGAO_CANMOVE | SFGAO_CANDELETE,
                    _ => SFGAO_CANCOPY,
                };
                let flags =
                    unsafe { item.GetAttributes(needed | SFGAO_FILESYSTEM) }.map_err(read_error)?;
                if flags.contains(SFGAO_FILESYSTEM) || !flags.contains(needed) {
                    return Err(windows_error(
                        ERROR_NOT_SUPPORTED,
                        "This Shell item cannot be pasted here",
                    ));
                }
            }
        }
        // Keep the Shell item identity from the clipboard instead of reparsing its displayed path.
        items.push(item);
    }
    Ok(items)
}

fn unchanged_clipboard(sequence: u32) -> bool {
    sequence != 0 && sequence == unsafe { GetClipboardSequenceNumber() }
}

fn current_ole_clipboard(sequence: u32) -> Option<IDataObject> {
    if !unchanged_clipboard(sequence) {
        return None;
    }
    let source = unsafe { OleGetClipboard() }.ok()?;
    unchanged_clipboard(sequence).then_some(source)
}

impl ClipboardTransfer {
    fn finish(self) {
        if self.transfer != Transfer::Move || !unchanged_clipboard(self.sequence) {
            return;
        }
        if let Some(source) = current_ole_clipboard(self.sequence) {
            // The target moved the files. Notify Explorer without asking it to delete originals.
            let _ = set_ole_drop_effect(&source, CFSTR_PERFORMEDDROPEFFECT, DROPEFFECT_NONE.0);
            let _ = set_ole_drop_effect(&source, CFSTR_PASTESUCCEEDED, DROPEFFECT_MOVE.0);
        }
        if let Ok(_clipboard) = Clipboard::open(None) {
            // Check again while holding the clipboard, since a newer copy or cut may have arrived.
            if unchanged_clipboard(self.sequence) {
                let _ = unsafe { EmptyClipboard() };
            }
        }
    }
}

fn set_ole_drop_effect(
    source: &IDataObject,
    name: PCWSTR,
    effect: u32,
) -> windows::core::Result<()> {
    let format = FORMATETC {
        cfFormat: clipboard_format(name)? as u16,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    };
    let block = GlobalBlock::from_bytes(&effect.to_le_bytes())?;
    let medium = STGMEDIUM {
        tymed: TYMED_HGLOBAL.0 as u32,
        u: STGMEDIUM_0 { hGlobal: block.0 },
        ..Default::default()
    };
    // With fRelease=false, the caller remains responsible for the block.
    unsafe { source.SetData(&format, &medium, false) }
}

mod new_item;
pub(crate) use new_item::{NewType, new_types, value as registered_text};

/// Windows Server lacks some of what Windows 11 has. A test that needs such a thing prints
/// "Skipped:" with the reason and leaves out that check alone. On Windows 11 none is left out.
#[cfg(test)]
pub(crate) fn on_windows_server() -> bool {
    use windows::Win32::UI::Shell::{IsOS, OS_ANYSERVER};
    unsafe { IsOS(OS_ANYSERVER) }.as_bool()
}

#[cfg(test)]
mod several_tests {
    use super::several;
    use std::{collections::HashSet, sync::Mutex, thread, time::Duration};

    #[test]
    fn answers_keep_the_order_of_the_questions() {
        assert!(several(&[] as &[u8], |_| 0).is_empty());
        for count in [1, 3, 40] {
            let asked: Vec<usize> = (0..count).collect();
            let threads = Mutex::new(HashSet::new());
            let answers = several(&asked, |&number| {
                threads.lock().unwrap().insert(thread::current().id());
                // The first ones take longest.
                thread::sleep(Duration::from_micros(((count - number) * 100) as u64));
                number * 2
            });
            assert_eq!(answers, asked.iter().map(|n| n * 2).collect::<Vec<_>>());
            assert!(threads.lock().unwrap().len() <= 4);
        }
    }
}

#[cfg(test)]
mod open_tests {
    use super::*;

    #[test]
    fn programs_use_their_own_shell_directory() {
        for (file, expected) in [
            (r"D:\Games\Folder Ω\Launch.ExE", r"D:\Games\Folder Ω"),
            (r"C:\tool.com", r"C:\"),
            (r"\\?\D:\tools\start.BAT", r"D:\tools"),
            (r"\\?\UNC\server\share\dir\start.cmd", r"\\server\share\dir"),
        ] {
            let folder = program_directory(Path::new(file)).unwrap();
            assert_eq!(
                shell_path(folder).unwrap(),
                shell_path(Path::new(expected)).unwrap()
            );
        }
    }

    #[test]
    fn shortcuts_and_documents_keep_the_shell_default() {
        for file in [
            "Launch.exe.LNK",
            "Site.url",
            "app.exe.txt",
            "notes.pdf",
            "README",
        ] {
            assert_eq!(
                program_directory(&Path::new(r"C:\Desktop").join(file)),
                None
            );
        }
    }
}
