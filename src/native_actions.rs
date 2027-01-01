use crate::locale::{Text, tr};
use crate::log;
use crate::shell::{
    items::offers::{Chosen, Offers, read_files},
    windows_error,
};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{
    ERROR_BAD_PATHNAME, ERROR_CAN_NOT_COMPLETE, ERROR_FILE_NOT_FOUND, ERROR_INVALID_DRIVE,
    ERROR_INVALID_WINDOW_HANDLE, ERROR_NO_ASSOCIATION, ERROR_PATH_NOT_FOUND,
};

use crate::shell::Apartment;
use windows::Win32::Foundation::{E_ABORT, ERROR_CANCELLED, ERROR_REQUEST_ABORTED, HWND};
use windows::Win32::System::Com::{CoTaskMemFree, IDataObject};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Shell::{
    ASSOC_FILTER_RECOMMENDED, IAssocHandler, OAIF_EXEC, OPENASINFO, SEE_MASK_FLAG_NO_UI,
    SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC, SHAssocEnumHandlers, SHELLEXECUTEINFOW,
    SHOpenWithDialog, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SW_SHOWNORMAL};
use windows::core::{Error, PCWSTR, w};

use crate::shell::{publish_clipboard_format, shell_path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PictureAction {
    Wallpaper,
    RotateLeft,
    RotateRight,
}

impl PictureAction {
    pub(crate) fn text(self) -> Text {
        match self {
            Self::Wallpaper => Text::SetAsBackground,
            Self::RotateLeft => Text::RotateLeft,
            Self::RotateRight => Text::RotateRight,
        }
    }
    pub(crate) fn label(self) -> &'static str {
        tr(self.text())
    }

    fn verb(self) -> PCWSTR {
        match self {
            Self::Wallpaper => w!("setdesktopwallpaper"),
            Self::RotateLeft => w!("rotate270"),
            Self::RotateRight => w!("rotate90"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PlaceVerb {
    PinStart,
    UnpinStart,
    MapDrive,
    DisconnectDrive,
    AddNetworkLocation,
    Format,
    EmptyBin,
    CleanUp,
    Optimize,
    MediaServer,
}
impl PlaceVerb {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::PinStart => tr(Text::PinToStart),
            Self::UnpinStart => tr(Text::UnpinFromStart),
            Self::MapDrive => tr(Text::MapNetworkDrive),
            Self::DisconnectDrive => tr(Text::DisconnectNetworkDrive),
            Self::AddNetworkLocation => tr(Text::AddNetworkLocation),
            Self::Format => tr(Text::FormatDrive),
            Self::EmptyBin => tr(Text::EmptyRecycleBin),
            Self::CleanUp => tr(Text::CleanUpDrive),
            Self::Optimize => tr(Text::OptimizeDrive),
            Self::MediaServer => tr(Text::MediaServer),
        }
    }
    /// What the command bar calls it, where three dots do not say that more is to come.
    pub(crate) fn command_label(self) -> &'static str {
        match self {
            Self::MapDrive => tr(Text::MapDriveCommand),
            Self::DisconnectDrive => tr(Text::DisconnectDriveCommand),
            Self::Format => tr(Text::FormatDriveCommand),
            _ => self.label(),
        }
    }
    /// Those Windows has no menu row for are in its store of commands.
    fn stored(self) -> Option<&'static str> {
        Some(match self {
            Self::CleanUp => "Windows.CleanUp",
            Self::Optimize => "Windows.Defragment",
            Self::MediaServer => "Windows.AddMediaServer",
            _ => return None,
        })
    }
    pub(crate) fn name(self) -> Option<&'static str> {
        Some(match self {
            Self::PinStart => "PinToStartScreen",
            Self::UnpinStart => "UnpinFromStart",
            Self::MapDrive => "connectNetworkDrive",
            Self::DisconnectDrive => "disconnectNetworkDrive",
            Self::AddNetworkLocation | Self::CleanUp | Self::Optimize | Self::MediaServer => {
                return None;
            }
            Self::Format => "format",
            Self::EmptyBin => "empty",
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Availability {
    Keep,
    Free,
}
impl Availability {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Keep => tr(Text::KeepOnDevice),
            Self::Free => tr(Text::FreeUpSpace),
        }
    }
    pub(crate) fn verb(self) -> &'static str {
        match self {
            Self::Keep => "MakeAvailableOffline",
            Self::Free => "MakeAvailableOnline",
        }
    }
}

#[derive(Debug)]
pub(crate) enum Request {
    RemovePcIcon,
    Availability(Vec<PathBuf>, Availability),
    Extension(crate::shell::extensions::Choice),
    Place(PathBuf, PlaceVerb),
    Picture(Vec<PathBuf>, PictureAction),
    /// One of the items' own commands, by its Shell name.
    Verb(Vec<PathBuf>, std::borrow::Cow<'static, str>),
    AiAction(PathBuf, crate::shell::ai_actions::AiAction),
    PinFolders(Vec<PathBuf>, bool),
    Favorite(Vec<PathBuf>),
    RemoveFromHome(Vec<PathBuf>, crate::home::Removal),
    Properties(PathBuf),
    /// A folder's Properties sheet, opened at its Customize page.
    Customize(PathBuf),
    /// One Properties sheet for a whole selection, which the Shell shows for several items.
    PropertiesMany(Vec<PathBuf>),

    OpenWith(PathBuf),
    Share(Vec<PathBuf>),
    CopyPaths(Vec<PathBuf>),
    /// Explorer's "Pin to Quick access" and "Unpin from Quick access", which are the folder's
    /// own Shell verbs.
    PinToQuickAccess(PathBuf),
    /// Folders dropped between two pins.
    PinBetween(Vec<PathBuf>, crate::shell::pins::Gap),
    UnpinFromQuickAccess(PathBuf),
    /// Takes a folder used lately off Quick access.
    RemoveFromQuickAccess(PathBuf),
    /// Opens a file with one of the programs Explorer's own Open with list names for its type.
    OpenWithProgram {
        path: PathBuf,
        name: String,
    },
    /// Explorer's Folder Options dialog, which the ⋯ menu's Options opens.
    FolderOptions,
    DefaultManager,
    /// Installs the search service, which an administrator has to approve.
    ApproveSearch,
    FastSearch(bool),
    /// The Shell's Create Shortcut wizard, which the New menu's Shortcut row starts in the
    /// folder being viewed.
    NewShortcut(PathBuf),
}

impl Request {
    /// Whether the user is asked to confirm it first.
    pub(crate) fn asks(&self) -> bool {
        matches!(self, Self::DefaultManager | Self::ApproveSearch)
    }

    /// Whether a paste right after it needs what it leaves on the clipboard.
    pub(crate) fn uses_clipboard(&self) -> bool {
        match self {
            Self::CopyPaths(_) => true,
            Self::Verb(_, verb) => matches!(verb.as_ref(), "copy" | "cut"),
            _ => false,
        }
    }
}

/// Links and system settings are external launches too. A capture session
/// may navigate our own windows but must never activate another app.
pub(crate) fn open_link(url: &str, cx: &mut gpui::App) {
    if crate::shell::capture::allow_operation("Open external link").is_ok() {
        cx.open_url(url);
    }
}

/// Runs on the background shell worker. An empty error string indicates cancellation.
/// Success for Properties means the Shell accepted the request to display the sheet.
pub(crate) fn execute(request: Request, owner_hwnd: Option<isize>) -> Result<(), String> {
    log::timed(&log::name(&request), || perform(request, owner_hwnd))
}

fn perform(request: Request, owner_hwnd: Option<isize>) -> Result<(), String> {
    // These setup actions guard the actual change themselves, so the comparison driver
    // can cancel the confirmation dialog or use an isolated test index.
    if !request.asks() && !matches!(request, Request::FastSearch(_)) {
        crate::shell::capture::allow_operation("Shell action")?;
    }
    let _running = crate::shell::running::Running::start();
    let owner = owner_hwnd
        .map(|handle| HWND(handle as *mut _))
        .filter(|handle| unsafe { IsWindow(Some(*handle)).as_bool() });
    match request {
        Request::RemovePcIcon => crate::shell::labels::remove_pc_icon(owner),
        Request::Availability(paths, option) => {
            let _apartment = Apartment::ole()?;
            crate::shell::items::invoke(&paths, option.verb(), owner)
        }
        Request::Extension(action) => action.invoke(owner),
        Request::Place(path, verb) => {
            let _apartment = Apartment::ole()?;
            if verb == PlaceVerb::Format {
                return format_dialog(&path, owner);
            }
            if let Some(command) = verb.stored() {
                return crate::shell::commands::run_stored(command, &[path]);
            }
            match verb.name() {
                Some(name) => crate::shell::items::invoke(&[path], name, owner),
                None => run_dll(
                    w!("shwebsvc.dll,AddNetPlaceRunDll"),
                    owner,
                    "Could not add a network location",
                ),
            }
        }
        Request::Picture(paths, action) => {
            let _apartment = Apartment::ole()?;
            match paths.as_slice() {
                [path] => invoke_verb(path, action.verb(), owner, action.label()),
                _ => {
                    let verb = unsafe { action.verb().to_string() }.map_err(|e| e.to_string())?;
                    crate::shell::items::invoke(&paths, &verb, owner)
                }
            }
        }

        Request::AiAction(path, action) => {
            let _apartment = Apartment::ole()?;
            launch_link(&action.link_for(&path)?, owner)
        }
        Request::PinFolders(paths, pin) => {
            let _apartment = Apartment::ole()?;
            let verb = if pin { "pintohome" } else { "unpinfromhome" };
            crate::shell::items::invoke(&paths, verb, owner)
        }
        Request::Favorite(paths) => {
            let _apartment = Apartment::ole()?;
            crate::shell::items::invoke(&paths, "pintohomefile", owner)
        }
        Request::RemoveFromHome(paths, removal) => {
            // "remove" only has the intended meaning on a child of Home.
            // Never send this command to a filesystem item or substitute Delete.
            let _apartment = Apartment::ole()?;
            let menu = crate::home::files(paths).context(owner.unwrap_or_default())?;
            crate::shell::items::invoke_context(menu, removal.verb(), owner)
        }
        Request::CopyPaths(paths) => copy_paths(&paths, owner),
        Request::DefaultManager => crate::default_manager::configure(owner),
        Request::ApproveSearch => {
            crate::shell::search_service::approve(owner.map(|hwnd| hwnd.0 as isize))
        }
        Request::FastSearch(on) => crate::shell::search_service::switch(on),
        Request::Verb(paths, verb) => {
            if !matches!(&*verb, "copy" | "cut") {
                return crate::shell::items::invoke_and_stay(paths, verb.into_owned(), owner);
            }
            let _apartment = Apartment::ole()?;
            crate::shell::items::invoke(&paths, &verb, owner)?;
            // What was copied has to outlive this thread.
            unsafe { windows::Win32::System::Ole::OleFlushClipboard() }
                .map_err(|error| crate::shell::failed("Could not copy the items", error))
        }
        Request::Properties(path) if crate::shell::items::name(&path).is_some() => {
            crate::shell::items::invoke_and_stay(vec![path], "properties".into(), owner)
        }
        Request::Properties(path) => crate::shell::items::run_and_stay(owner, move |owner| {
            properties(&path, PCWSTR::null(), owner)
        }),
        Request::Customize(path) => crate::shell::items::run_and_stay(owner, move |owner| {
            // Windows knows the page by this name in every language.
            properties(&path, w!("Customize"), owner)
        }),
        Request::PropertiesMany(paths) => {
            crate::shell::items::invoke_and_stay(paths, "properties".into(), owner)
        }
        Request::OpenWith(path) => {
            let _apartment = Apartment::initialize()?;
            open_with(&path, owner)
        }

        Request::Share(paths) => {
            let _apartment = Apartment::ole()?;
            crate::shell::items::invoke(&paths, "Windows.ModernShare", owner)
        }
        Request::OpenWithProgram { path, name } => open_with_program(&path, &name),
        Request::PinBetween(folders, gap) => crate::shell::pins::place(&folders, &gap),
        Request::PinToQuickAccess(path) if crate::shell::items::name(&path).is_some() => {
            let _apartment = Apartment::ole()?;
            crate::shell::items::invoke(&[path], "pintohome", owner)
        }
        Request::PinToQuickAccess(path) => {
            let _apartment = Apartment::initialize()?;
            invoke_verb(&path, w!("pintohome"), owner, "Could not pin the folder")
        }
        Request::UnpinFromQuickAccess(path) => {
            let _apartment = Apartment::ole()?;
            // The verb belongs to the item inside Quick access, including
            // virtual folders such as the Recycle Bin.
            let objects = crate::page::shell::Objects {
                root: crate::shell::home::QUICK_ACCESS,
                title: tr(Text::QuickAccess),
                folders_only: true,
                paths: vec![path.clone()],
            };
            if let Ok(menu) = objects.context(owner.unwrap_or_default()) {
                crate::shell::items::invoke_context(menu, "unpinfromhome", owner)
            } else {
                invoke_verb(
                    &path,
                    w!("unpinfromhome"),
                    owner,
                    "Could not unpin the folder",
                )
            }
        }
        Request::RemoveFromQuickAccess(path) => {
            let _apartment = Apartment::ole()?;
            // Only the item inside Quick access has this verb.
            let objects = crate::page::shell::Objects {
                root: crate::shell::home::QUICK_ACCESS,
                title: tr(Text::QuickAccess),
                folders_only: true,
                paths: vec![path],
            };
            let menu = objects.context(owner.unwrap_or_default())?;
            crate::shell::items::invoke_context(menu, "removefromhome", owner)
        }
        Request::FolderOptions => {
            let _apartment = Apartment::ole()?;
            folder_options(owner)
        }
        Request::NewShortcut(folder) => {
            let _apartment = Apartment::initialize()?;
            // The wizard takes the shortcut file it fills in; the Shell's own New > Shortcut
            // makes an empty one and hands it the same way.
            let target = crate::shell::create::exclusive(
                &folder,
                &format!("{}.lnk", tr(Text::NewShortcutName)),
                |_| Ok(()),
            )?;
            let arguments = format!("appwiz.cpl,NewLinkHere \"{}\"", target.display());
            let wide: Vec<u16> = arguments.encode_utf16().chain([0]).collect();
            run_dll(
                PCWSTR(wide.as_ptr()),
                owner,
                "Could not start the shortcut wizard",
            )
        }
    }
}

/// The native dialog owns all decisions. Only an absolute drive root may
/// request it, never a selected file or an inferred volume.
fn format_dialog(path: &Path, owner: Option<HWND>) -> Result<(), String> {
    use std::path::{Component, Prefix};
    use windows::Win32::UI::Shell::{
        SHFMT_CANCEL, SHFMT_ERROR, SHFMT_ID_DEFAULT, SHFMT_NOFORMAT, SHFMT_OPT_NONE, SHFormatDrive,
    };
    let owner = owner.ok_or_else(|| {
        windows_error(
            ERROR_INVALID_WINDOW_HANDLE,
            "The drive dialog needs an open window",
        )
    })?;
    let drive = match path.components().next() {
        Some(Component::Prefix(p)) if path.is_absolute() && path.parent().is_none() => {
            match p.kind() {
                Prefix::Disk(letter) if letter.is_ascii_alphabetic() => {
                    u32::from(letter.to_ascii_uppercase() - b'A')
                }
                _ => return Err(windows_error(ERROR_INVALID_DRIVE, "Select a local drive")),
            }
        }
        _ => return Err(windows_error(ERROR_INVALID_DRIVE, "Select a drive root")),
    };
    let status = unsafe { SHFormatDrive(owner, drive, SHFMT_ID_DEFAULT, SHFMT_OPT_NONE) };
    if status == SHFMT_CANCEL.0 {
        return Err(String::new());
    }
    if status == SHFMT_ERROR.0 || status == SHFMT_NOFORMAT.0 {
        return Err(windows_error(
            ERROR_CAN_NOT_COMPLETE,
            "Windows cannot format this drive",
        ));
    }
    Ok(())
}

/// The Shell's data object for a set of items: what an item's own handlers take when they are
/// asked to act on them, for the properties sheet and for opening a file with a named program.
fn item_data_object(paths: &[PathBuf]) -> Result<IDataObject, String> {
    crate::shell::items::data(paths)
}

/// Invokes one of an item's own Shell verbs, as Explorer's command does.
fn invoke_verb(
    path: &Path,
    verb: PCWSTR,
    owner: Option<HWND>,
    context: &str,
) -> Result<(), String> {
    let path = shell_path(path)?;
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        hwnd: owner.unwrap_or_default(),
        lpVerb: verb,
        lpFile: PCWSTR(path.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(|error| dialog_error(context, error))
}

/// Hands a link to the program that declared it.
fn launch_link(link: &str, owner: Option<HWND>) -> Result<(), String> {
    let link: Vec<u16> = link.encode_utf16().chain([0]).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        hwnd: owner.unwrap_or_default(),
        lpFile: PCWSTR(link.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }
        .map_err(|error| dialog_error("Could not open the program", error))
}

/// Runs one of the Shell's own dialogs through rundll32, as Explorer's commands start them.
fn run_dll(arguments: PCWSTR, owner: Option<HWND>, context: &str) -> Result<(), String> {
    let mut system = [0u16; 32768];
    let n = unsafe {
        windows::Win32::System::SystemInformation::GetSystemDirectoryW(Some(&mut system))
    } as usize;
    if n == 0 || n >= system.len() {
        return Err(windows_error(
            ERROR_PATH_NOT_FOUND,
            "Could not locate the Windows system directory",
        ));
    }
    let exe = system[..n]
        .iter()
        .copied()
        .chain(r"\rundll32.exe".encode_utf16())
        .chain([0])
        .collect::<Vec<_>>();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        hwnd: owner.unwrap_or_default(),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: arguments,
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(|error| dialog_error(context, error))
}

/// Folder Options over the window it was asked for in, which waits for it. Windows has its three
/// pages as an extension that a file manager puts in a dialog of its own.
fn folder_options(owner: Option<HWND>) -> Result<(), String> {
    use windows::{
        Win32::{
            Foundation::LPARAM,
            System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            UI::{
                Controls::{HPROPSHEETPAGE, PROPSHEETHEADERW_V2, PropertySheetW},
                HiDpi::GetDpiForWindow,
                Shell::IShellPropSheetExt,
                WindowsAndMessaging::{
                    CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_CHILD, WS_DISABLED,
                },
            },
        },
        core::{BOOL, GUID, HSTRING},
    };
    const PAGES: GUID = GUID::from_u128(0x6d5313c0_8c62_11d1_b2cd_006097df8c11);
    const ABOVE_PANE: i32 = 136;
    const STEP: i32 = 16;
    unsafe extern "system" fn add(page: HPROPSHEETPAGE, pages: LPARAM) -> BOOL {
        // Called back while AddPages below still borrows the list.
        unsafe { (*(pages.0 as *mut Vec<HPROPSHEETPAGE>)).push(page) };
        true.into()
    }
    let failed = |error| dialog_error("Could not open Folder Options", error);
    let title = HSTRING::from(tr(Text::FolderOptions));
    unsafe {
        let source: IShellPropSheetExt =
            CoCreateInstance(&PAGES, None, CLSCTX_INPROC_SERVER).map_err(failed)?;
        let _site = crate::shell::site::Lent::to(&source, owner.unwrap_or_default());
        let mut pages: Vec<HPROPSHEETPAGE> = Vec::new();
        source
            .AddPages(Some(add), LPARAM(std::ptr::from_mut(&mut pages) as isize))
            .map_err(failed)?;
        // Explorer's sheet opens a step inside the folder's pane, under the command bar.
        // Windows takes the corner of the window it is given and the owner that one is in.
        let corner = owner.and_then(|owner| {
            let points = |n: i32| n * GetDpiForWindow(owner) as i32 / 96;
            let style = WS_CHILD | WS_DISABLED;
            let none = WINDOW_EX_STYLE::default();
            CreateWindowExW(
                none,
                w!("Static"),
                None,
                style,
                points(STEP),
                points(ABOVE_PANE + STEP),
                0,
                0,
                Some(owner),
                None,
                None,
                None,
            )
            .ok()
        });
        let mut header = PROPSHEETHEADERW_V2 {
            dwSize: size_of::<PROPSHEETHEADERW_V2>() as u32,
            hwndParent: corner.unwrap_or(owner.unwrap_or_default()),
            pszCaption: PCWSTR(title.as_ptr()),
            nPages: pages.len() as u32,
            ..Default::default()
        };
        header.Anonymous3.phpage = pages.as_mut_ptr();
        let shown = PropertySheetW(&mut header);
        let error = Error::from_thread();
        if let Some(corner) = corner {
            let _ = DestroyWindow(corner);
        }
        if shown == -1 {
            return Err(failed(error));
        }
    }
    Ok(())
}

/// The sheet of what is on the disk there, opened at a page if one is named. The user's own folder is
/// a place on the desktop too, and that one's "properties" command fails.
fn properties(path: &Path, page: PCWSTR, owner: Option<HWND>) -> Result<(), String> {
    use windows::Win32::UI::Shell::{SHOP_FILEPATH, SHObjectProperties};
    let path = shell_path(path)?;
    unsafe { SHObjectProperties(owner, SHOP_FILEPATH, PCWSTR(path.as_ptr()), page) }
        .ok()
        .map_err(|error| dialog_error("Could not show the item properties", error))
}

fn open_with(path: &Path, owner: Option<HWND>) -> Result<(), String> {
    let path = shell_path(path)?;
    let info = OPENASINFO {
        pcszFile: PCWSTR(path.as_ptr()),
        pcszClass: PCWSTR::null(),
        // Let Windows show the application picker and launch the selected application.
        oaifInFlags: OAIF_EXEC,
    };
    unsafe { SHOpenWithDialog(owner, &info) }
        .map_err(|error| dialog_error("Could not open the application picker", error))
}

/// The programs Explorer's Open with list offers for a file, by the name each shows: the type's
/// own recommended Shell handlers, which is the list Explorer builds that submenu from.
#[derive(Clone, Debug)]
pub(crate) struct Program {
    pub name: String,
    pub key: String,
    pub icon: Option<String>,
    pub default: bool,
}

fn program_id(handler: &IAssocHandler) -> Option<String> {
    let raw = unsafe { handler.GetName() }.ok()?;
    if raw.is_null() {
        return None;
    }
    let result = unsafe { raw.to_string() }.ok().filter(|s| !s.is_empty());
    unsafe { CoTaskMemFree(Some(raw.0.cast())) };
    result
}

fn icon_for(handler: &IAssocHandler, key: &str) -> Option<String> {
    let mut path = windows::core::PWSTR::null();
    let mut index = 0;
    let result = unsafe { handler.GetIconLocation(&mut path, &mut index) };
    if !path.is_null() {
        let file = unsafe { path.to_string() }.ok();
        unsafe { CoTaskMemFree(Some(path.0.cast())) };
        if result.is_ok()
            && let Some(file) = file.filter(|s| !s.is_empty() && !s.starts_with('@'))
        {
            return Some(format!("{file},{index}"));
        }
    }
    if Path::new(key).is_absolute() {
        Some(format!("{key},0"))
    } else if key.contains('!') {
        Some(format!(r"shell:AppsFolder\{key}"))
    } else {
        None
    }
}

/// Explorer uses the application assigned to the Open verb for folders.
pub(crate) fn folder_application() -> String {
    use windows::{
        Win32::UI::Shell::{ASSOCF_INIT_FIXED_PROGID, ASSOCSTR_EXECUTABLE, AssocQueryStringW},
        core::{PWSTR, w},
    };
    for class in [w!("Directory"), w!("Folder")] {
        let mut buffer = [0; 1024];
        let mut length = buffer.len() as u32;
        let result = unsafe {
            AssocQueryStringW(
                ASSOCF_INIT_FIXED_PROGID,
                ASSOCSTR_EXECUTABLE,
                class,
                w!("open"),
                Some(PWSTR(buffer.as_mut_ptr())),
                &mut length,
            )
        };
        if result.is_ok()
            && let Some(n) = buffer.iter().position(|&word| word == 0)
            && let Ok(path) = String::from_utf16(&buffer[..n])
            && crate::shell::content::fixed_drive(Path::new(&path))
        {
            return format!("{path},0");
        }
    }
    r"%SystemRoot%\explorer.exe,0".into()
}

#[derive(Default)]
pub(crate) struct Associations {
    /// Whether Windows has been asked for all of this. The menu knows `offers` before that.
    pub complete: bool,
    pub new_menu: bool,
    pub wallpaper: bool,
    pub rotate: bool,
    pub programs: Vec<Program>,
    pub store: Option<String>,
    /// What the menu takes from the type. None until Windows has been asked.
    pub offers: Option<Offers>,
}

/// The Store understands an extension without a dot. Never pass a file
/// name, directory or additional query parameters to the search handler.
fn store_search(path: &Path) -> Option<String> {
    use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
    let extension = path.extension()?.to_str().filter(|ext| !ext.is_empty())?;
    let escaped = utf8_percent_encode(extension, NON_ALPHANUMERIC);
    Some(format!("ms-windows-store://assoc/?FileExt={escaped}"))
}

/// Query the effective association on the same worker as Open with. A
/// registered New verb makes Explorer expose its normal creation submenu.
/// We never need to read or launch the verb's command line. The first file
/// is the one the menu was opened on. A shortcut has the programs of its target.
pub(crate) fn file_associations(chosen: Chosen) -> Associations {
    use windows::Win32::UI::Shell::{
        ASSOCF_NONE, ASSOCSTR_APPID, ASSOCSTR_COMMAND, ASSOCSTR_FRIENDLYAPPNAME, AssocQueryStringW,
    };
    let mut associations = Associations {
        complete: true,
        ..Associations::default()
    };
    let Ok(_apartment) = Apartment::ole() else {
        return associations;
    };
    associations.offers = read_files(chosen);
    let Some(path) = associations
        .offers
        .as_ref()
        .map(|offers| offers.subject.clone())
    else {
        return associations;
    };
    let path = path.as_path();
    associations.store = store_search(path).filter(|_| {
        winreg::RegKey::predef(winreg::enums::HKEY_CLASSES_ROOT)
            .open_subkey("ms-windows-store")
            .is_ok()
    });
    let Some(extension) = extension_wide(path) else {
        return associations;
    };
    let ext = PCWSTR(extension.as_ptr());
    associations.new_menu = {
        let mut length = 0;
        let result = unsafe {
            AssocQueryStringW(
                ASSOCF_NONE,
                ASSOCSTR_COMMAND,
                ext,
                w!("new"),
                None,
                &mut length,
            )
        };
        result.is_ok() && length > 1
    };
    if let Some((wallpaper, rotate)) = crate::shell::items::picture_commands(path) {
        associations.wallpaper = wallpaper;
        associations.rotate = rotate;
    }
    let property = |kind| {
        let mut buffer = [0u16; 512];
        let mut n = buffer.len() as u32;
        let hr = unsafe {
            AssocQueryStringW(
                ASSOCF_NONE,
                kind,
                ext,
                PCWSTR::null(),
                Some(windows::core::PWSTR(buffer.as_mut_ptr())),
                &mut n,
            )
        };
        (hr == windows::Win32::Foundation::S_OK && n > 1).then(|| {
            String::from_utf16_lossy(
                buffer
                    .get(..n.saturating_sub(1) as usize)
                    .unwrap_or_default(),
            )
        })
    };
    let default = property(ASSOCSTR_FRIENDLYAPPNAME).unwrap_or_default();
    let mut programs = handlers(&extension)
        .into_iter()
        .map(|(handler, name)| {
            let key = program_id(&handler).unwrap_or_else(|| name.clone());
            let default = name.eq_ignore_ascii_case(&default);
            let icon = icon_for(&handler, &key).or_else(|| {
                // Some packaged applications return only a display name and
                // an indirect resource. Use their AppUserModelID with AppsFolder.
                if !default {
                    return None;
                }
                let id = property(ASSOCSTR_APPID)?;
                id.contains('!').then(|| format!(r"shell:AppsFolder\{id}"))
            });
            Program {
                default,
                name,
                key,
                icon,
            }
        })
        .collect::<Vec<_>>();
    // Explorer lists them by name, whichever opens the type.
    programs.sort_by_cached_key(|program| crate::listing::NaturalName::new(&program.name));
    associations.programs = programs;
    associations
}

fn open_with_program(path: &Path, name: &str) -> Result<(), String> {
    let _apartment = Apartment::initialize()?;
    let Some(extension) = extension_wide(path) else {
        return Err(windows_error(
            ERROR_NO_ASSOCIATION,
            "has no file type to open it with",
        ));
    };
    let item = item_data_object(&[path.to_path_buf()])?;
    for (handler, label) in handlers(&extension) {
        if program_id(&handler).unwrap_or(label) == name {
            return unsafe { handler.Invoke(&item) }
                .map_err(|error| dialog_error("Could not open the item with that program", error));
        }
    }
    Err(windows_error(
        ERROR_NO_ASSOCIATION,
        "Windows no longer offers this program for this kind of file",
    ))
}

/// The file type's own handlers, with the name each shows, in the Shell's order. Explorer's list
/// is the recommended ones.
fn handlers(extension: &[u16]) -> Vec<(IAssocHandler, String)> {
    let mut found = Vec::new();
    let Ok(handlers) =
        (unsafe { SHAssocEnumHandlers(PCWSTR(extension.as_ptr()), ASSOC_FILTER_RECOMMENDED) })
    else {
        return found;
    };
    // The list is read a batch at a time until it runs out.
    loop {
        let mut batch: [Option<IAssocHandler>; 16] = Default::default();
        let mut fetched = 0u32;
        if unsafe { handlers.Next(&mut batch, Some(&mut fetched)) }.is_err() || fetched == 0 {
            break;
        }
        for handler in batch.into_iter().take(fetched as usize).flatten() {
            let Ok(name) = (unsafe { handler.GetUIName() }) else {
                continue;
            };
            if name.is_null() {
                continue;
            }
            let label = String::from_utf16_lossy(unsafe { name.as_wide() });
            unsafe { CoTaskMemFree(Some(name.0.cast())) };
            found.push((handler, label));
        }
    }
    found
}

/// The file's extension as the Shell names it in an association list, which is what
/// SHAssocEnumHandlers looks a type up by.
fn extension_wide(path: &Path) -> Option<Vec<u16>> {
    let extension = path.extension()?;
    let mut wide: Vec<u16> = OsStr::new(".")
        .encode_wide()
        .chain(extension.encode_wide())
        .collect();
    wide.push(0);
    Some(wide)
}

fn dialog_error(context: &str, error: Error) -> String {
    if [
        ERROR_CANCELLED.to_hresult(),
        ERROR_REQUEST_ABORTED.to_hresult(),
        E_ABORT,
    ]
    .contains(&error.code())
    {
        return String::new();
    }
    crate::shell::failed(context, crate::shell::message(&error))
}

fn copy_paths(paths: &[PathBuf], owner: Option<HWND>) -> Result<(), String> {
    let text = encode_paths(paths)?;
    publish_clipboard_format(CF_UNICODETEXT.0 as u32, &text, owner)
        .map_err(|error| crate::shell::failed("Could not copy the paths to the clipboard", error))
}

fn encode_paths(paths: &[PathBuf]) -> Result<Vec<u8>, String> {
    if paths.is_empty() {
        return Err(windows_error(
            ERROR_FILE_NOT_FOUND,
            "Select at least one file or folder",
        ));
    }

    let mut text = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        if !path.is_absolute() {
            return Err(windows_error(
                ERROR_BAD_PATHNAME,
                "Invalid absolute file path",
            ));
        }
        if index > 0 {
            text.extend_from_slice(&[b'\r', 0, b'\n', 0]);
        }
        text.extend_from_slice(&[b'"', 0]);
        for unit in path.as_os_str().encode_wide() {
            if unit == 0 {
                return Err(windows_error(ERROR_BAD_PATHNAME, "Invalid file path"));
            }
            text.extend_from_slice(&unit.to_le_bytes());
        }
        text.extend_from_slice(&[b'"', 0]);
    }
    text.extend_from_slice(&[0, 0]);
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alone(paths: &[PathBuf]) -> Chosen<'_> {
        Chosen {
            paths,
            folders: false,
        }
    }

    #[test]
    fn association_without_an_extension_has_no_file_specific_actions() {
        let association = file_associations(alone(&["README".into()]));
        assert!(!association.new_menu && !association.wallpaper && !association.rotate);
    }

    #[test]
    #[ignore = "read-only check of Windows and Office associations in RSExplorerRef"]
    fn file_menu_capabilities() {
        for (file, create, picture) in [
            ("cover.png", false, true),
            ("notes.txt", false, false),
            ("Budget.xlsx", true, false),
            ("Report.docx", true, false),
            ("data.csv", false, false),
        ] {
            let path = Path::new(r"D:\RSExplorerRef").join(file);
            assert!(path.is_file());
            let assoc = file_associations(alone(std::slice::from_ref(&path)));
            println!(
                "{file} new={} wallpaper={} rotation={}",
                assoc.new_menu, assoc.wallpaper, assoc.rotate
            );
            assert_eq!(assoc.new_menu, create, "{file}");
            assert_eq!(assoc.wallpaper, picture, "{file}");
            if picture {
                use crate::shell::items::{VerbSet, menu_verbs};
                let verbs = menu_verbs(std::slice::from_ref(&path), VerbSet::All);
                let enabled = |name: &str| {
                    verbs
                        .iter()
                        .any(|v| v.enabled && v.name.eq_ignore_ascii_case(name))
                };
                assert_eq!(assoc.wallpaper, enabled("setdesktopwallpaper"));
                assert_eq!(assoc.rotate, enabled("rotate90") && enabled("rotate270"));
                assert!(
                    assoc
                        .programs
                        .iter()
                        .any(|app| app.default && app.icon.is_some())
                );
            }
            assert_eq!(assoc.rotate, picture, "{file}");
        }
    }

    #[test]
    #[ignore = "rotates a generated PNG through the installed Windows image handler"]
    fn rotate_disposable_picture_in_both_directions() {
        use image::{Rgb, RgbImage};
        use std::time::{Duration, Instant};
        let dir = std::env::temp_dir().join(format!("rsexplorer-rotation-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("rotation.png");
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
                let _ = std::fs::remove_dir(self.0.parent().unwrap());
            }
        }
        let _cleanup = Scratch(path.clone());
        let original = RgbImage::from_fn(48, 32, |x, y| Rgb([x as u8 * 5, y as u8 * 7, 103]));
        original.save(&path).unwrap();
        assert!(file_associations(alone(std::slice::from_ref(&path))).rotate);
        let right = image::imageops::rotate90(&original);
        for (action, expected) in [
            (PictureAction::RotateRight, &right),
            (PictureAction::RotateLeft, &original),
        ] {
            execute(Request::Picture(vec![path.clone()], action), None).unwrap();
            let start = Instant::now();
            loop {
                if let Ok(image) = image::open(&path)
                    && image.to_rgb8() == *expected
                {
                    break;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(6),
                    "{action:?} failed to rotate the test pixels"
                );
                std::thread::sleep(Duration::from_millis(40));
            }
        }
    }

    #[test]
    fn store_search_sends_only_one_escaped_extension() {
        let search = |file: &str| store_search(Path::new(file));
        let prefix = "ms-windows-store://assoc/?FileExt=";
        assert_eq!(
            search(r"D:\private\name.v1.pdf"),
            Some(format!("{prefix}pdf"))
        );
        assert_eq!(
            search("file.x&y=#中"),
            Some(format!("{prefix}x%26y%3D%23%E4%B8%AD"))
        );
        assert_eq!(search("README"), None);
        assert_eq!(search(".env"), None);
        assert_eq!(search("untitled."), None);
    }
}
