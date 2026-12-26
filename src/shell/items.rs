//! Full Shell identities for selections spanning one or many directories.
use crate::shell::{running::Running, windows_error};
use windows::Win32::Foundation::{
    ERROR_CAN_NOT_COMPLETE, ERROR_FILE_NOT_FOUND, ERROR_NO_ASSOCIATION, ERROR_NOT_SUPPORTED,
};
pub(crate) mod offers;
mod states;
pub(crate) use states::picture_commands;
use std::path::{Path, PathBuf};
use windows::{
    Win32::{
        System::Com::{CoTaskMemFree, IDataObject},
        UI::Shell::{
            BHID_DataObject, BHID_SFUIObject, Common::ITEMIDLIST, IContextMenu, IShellItemArray,
            SHCreateShellItemArrayFromIDLists, SHParseDisplayName,
        },
    },
    core::PCWSTR,
};

pub(crate) struct Pidl(pub(crate) *mut ITEMIDLIST);

/// Reuse the folder identity the directory scan has already resolved. Only
/// the owned ID list crosses threads. Each apartment creates its own item.
pub(crate) struct Parent {
    path: PathBuf,
    id: Box<[u8]>,
}

impl Parent {
    pub(crate) fn capture(
        path: &Path,
        item: &windows::Win32::UI::Shell::IShellItem2,
    ) -> Option<Self> {
        use windows::Win32::UI::Shell::{ILGetSize, SHGetIDListFromObject};
        let id = Pidl(unsafe { SHGetIDListFromObject(item) }.ok()?);
        if id.0.is_null() {
            return None;
        }
        // The Shell owns the format. Copy the full, terminated PIDL before
        // freeing the original allocation on the thread that obtained it.
        let size = unsafe { ILGetSize(Some(id.0)) } as usize;
        if size < 2 {
            return None;
        }
        let bytes = unsafe { std::slice::from_raw_parts(id.0.cast::<u8>(), size) };
        Some(Self {
            path: path.to_owned(),
            id: bytes.into(),
        })
    }

    fn bind(&self) -> Option<(PathBuf, super::IShellItem)> {
        use windows::Win32::UI::Shell::SHCreateItemFromIDList;
        // ITEMIDLIST is packed. The immutable bytes were copied verbatim
        // from a complete absolute identifier and live through the call.
        let item = unsafe { SHCreateItemFromIDList(self.id.as_ptr().cast()) }.ok()?;
        Some((self.path.clone(), item))
    }
}

/// Thread-local to one Shell operation. Parsing the full path for each visible
/// row repeatedly binds every ancestor. Keep only the last parent, so results
/// from multiple directories never retain a growing set of COM objects.
#[derive(Default)]
pub(crate) struct Siblings(std::cell::RefCell<Option<(PathBuf, super::IShellItem)>>);

impl Siblings {
    pub(crate) fn with_parent(parent: Option<&Parent>) -> Self {
        Self(std::cell::RefCell::new(parent.and_then(Parent::bind)))
    }

    pub(crate) fn item(&self, path: &Path) -> Option<super::IShellItem> {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::UI::Shell::SHCreateItemFromRelativeName;
        if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
            && super::shell_name_is_literal(name)
        {
            let folder = self
                .0
                .borrow()
                .as_ref()
                .filter(|(p, _)| p == parent)
                .map(|(_, item)| item.clone());
            let folder = folder.or_else(|| {
                let item = super::shell_item(parent).ok()?;
                *self.0.borrow_mut() = Some((parent.to_owned(), item.clone()));
                Some(item)
            });
            if let Some(folder) = folder {
                let child = name.encode_wide().chain([0]).collect::<Vec<_>>();
                if let Ok(item) =
                    unsafe { SHCreateItemFromRelativeName(&folder, PCWSTR(child.as_ptr()), None) }
                {
                    return Some(item);
                }
            }
        }
        super::shell_item(path).ok()
    }

    /// What `parse` gives, except that the folder is only looked up for the first item in it.
    /// That is nearly all of the work where thousands are selected.
    fn id(&self, path: &Path) -> Option<Pidl> {
        use windows::Win32::UI::Shell::SHGetIDListFromObject;
        if name(path).is_some() {
            return None;
        }
        let id = unsafe { SHGetIDListFromObject(&self.item(path)?) }.ok()?;
        (!id.is_null()).then_some(Pidl(id))
    }
}
impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.cast())) };
    }
}

/// What the Shell calls a place that is one of its own, or a library.
pub(crate) fn name(path: &Path) -> Option<std::borrow::Cow<'static, str>> {
    crate::listing::shell_namespace(path)
        .map(Into::into)
        .or_else(|| crate::listing::sources::library_name(path).map(Into::into))
        .or_else(|| {
            crate::listing::on_device(path).then(|| path.to_string_lossy().into_owned().into())
        })
}

/// What the Shell lets be done with one of its places.
pub(crate) fn rights(path: &Path) -> super::rights::Rights {
    use super::rights::Rights;
    use windows::Win32::UI::Shell::SHCreateItemFromIDList;
    let Ok(id) = parse(path) else {
        return Rights::default();
    };
    unsafe { SHCreateItemFromIDList::<super::IShellItem>(id.0) }
        .and_then(|item| unsafe { item.GetAttributes(Rights::ASKED) })
        .map(Rights::new)
        .unwrap_or_default()
}

/// Gives This PC or a library another name. Answers with where a library is now.
pub(super) fn rename(
    path: &Path,
    name: &str,
    owner: Option<windows::Win32::Foundation::HWND>,
) -> Result<Option<PathBuf>, String> {
    use windows::{
        Win32::UI::Shell::{
            IShellFolder, SHBindToParent, SHGDN_FOREDITING, SHGDN_INFOLDER, SHGDNF,
        },
        core::HSTRING,
    };
    let failed = |error| super::shell_error("Could not rename the item", error);
    let id = parse(path)?;
    let mut child = std::ptr::null_mut();
    let folder: IShellFolder = unsafe { SHBindToParent(id.0, Some(&mut child)) }.map_err(failed)?;
    let mut renamed = std::ptr::null_mut();
    unsafe {
        folder.SetNameOf(
            owner,
            child,
            &HSTRING::from(name),
            SHGDNF(SHGDN_INFOLDER.0 | SHGDN_FOREDITING.0),
            Some(&mut renamed),
        )
    }
    .map_err(failed)?;
    let renamed = Pidl(renamed);
    if renamed.0.is_null() || !crate::listing::sources::in_libraries(path) {
        return Ok(None);
    }
    let child = super::folder::Child {
        folder: &folder,
        pidl: renamed.0,
    };
    Ok(child
        .path()
        .and_then(|name| Some(path.with_file_name(name.file_name()?))))
}

pub(crate) fn parse(path: &Path) -> Result<Pidl, String> {
    let name = match name(path) {
        Some(shell) => shell.encode_utf16().chain([0]).collect(),
        None => super::shell_path(path)?,
    };
    let mut id = std::ptr::null_mut();
    if let Err(error) = unsafe { SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut id, 0, None) }
    {
        return cabinet_file(path).ok_or_else(|| error.to_string());
    }
    if id.is_null() {
        return Err(windows_error(
            ERROR_FILE_NOT_FOUND,
            "The Shell could not identify the item",
        ));
    }
    Ok(Pidl(id))
}

/// A cabinet lists what is in its folders, but cannot find it by the path it gives.
fn cabinet_file(path: &Path) -> Option<Pidl> {
    use super::{archive::Format, folder};
    use windows::Win32::UI::Shell::{
        SHCONTF_FOLDERS, SHCONTF_INCLUDEHIDDEN, SHCONTF_NONFOLDERS, SHGetIDListFromObject,
    };
    const TITLE: &str = "the cabinet";
    let cabinet = path
        .ancestors()
        .skip(1)
        .find(|parent| Format::of(parent) == Format::Cabinet && parent.is_file())?;
    let folder = folder::bind(cabinet.as_os_str(), TITLE).ok()?;
    let flags = SHCONTF_FOLDERS.0 | SHCONTF_NONFOLDERS.0 | SHCONTF_INCLUDEHIDDEN.0;
    let mut found = None;
    folder::enumerate_children(&folder, TITLE, flags, |folder, id| {
        let child = folder::Child { folder, pidl: id.0 };
        if child.path().as_deref() == Some(path) {
            found = child
                .item()
                .and_then(|item| unsafe { SHGetIDListFromObject(&item) }.ok())
                .filter(|id| !id.is_null())
                .map(Pidl);
        }
        found.is_none()
    })
    .ok()?;
    found
}

pub(super) fn array(paths: &[PathBuf]) -> Result<IShellItemArray, String> {
    if paths.is_empty() {
        return Err(windows_error(ERROR_FILE_NOT_FOUND, "No items selected"));
    }
    let owned = match paths {
        [path] => vec![parse(path)?],
        _ => {
            let near = Siblings::default();
            let ids = paths
                .iter()
                .map(|path| near.id(path).map_or_else(|| parse(path), Ok));
            ids.collect::<Result<Vec<_>, _>>()?
        }
    };
    let ids = owned.iter().map(|id| id.0.cast_const()).collect::<Vec<_>>();
    unsafe { SHCreateShellItemArrayFromIDLists(&ids) }.map_err(|err| err.to_string())
}

pub(crate) fn context(paths: &[PathBuf]) -> Result<IContextMenu, String> {
    if let Some(first) = paths.first()
        && paths.iter().skip(1).any(|p| p.parent() != first.parent())
    {
        return results_context(paths);
    }
    let array = array(paths)?;
    unsafe { array.BindToHandler(None, &BHID_SFUIObject) }.map_err(|err| err.to_string())
}

/// GetUIObjectOf takes children of a *single* folder. A search can select
/// identical filenames in unrelated folders, so give them a common Shell
/// parent, retaining the absolute identity of every member.
fn results_context(paths: &[PathBuf]) -> Result<IContextMenu, String> {
    use windows::Win32::{
        Foundation::{HWND, RECT},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::{
            Shell::{
                EBF_NODROPTARGET, EBO_NOPERSISTVIEWSTATE, EBO_NOTRAVELLOG, ExplorerBrowser,
                IExplorerBrowser, IFolderView, IResultsFolder, IShellFolder,
            },
            WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP},
        },
    };
    use windows::core::{Interface, w};
    // Explorer only exposes an initialized Results Folder through its view.
    // Use a hidden, non-persisted view on the menu STA just while obtaining
    // the command object. Never create one for an ordinary folder selection.
    struct View(HWND, IExplorerBrowser);
    impl Drop for View {
        fn drop(&mut self) {
            unsafe {
                let _ = self.1.Destroy();
                let _ = DestroyWindow(self.0);
            }
        }
    }
    let browser: IExplorerBrowser =
        unsafe { CoCreateInstance(&ExplorerBrowser, None, CLSCTX_INPROC_SERVER) }
            .map_err(|err| crate::shell::failed("Could not prepare the search results", err))?;
    let host = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("Static"),
            None,
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            None,
            None,
        )
    }
    .map_err(|err| crate::shell::failed("Could not prepare the search results", err))?;
    let host = View(host, browser);
    let browser = &host.1;
    let rect = RECT {
        right: 1,
        bottom: 1,
        ..Default::default()
    };
    let view: IFolderView = unsafe {
        browser
            .SetOptions(EBO_NOTRAVELLOG | EBO_NOPERSISTVIEWSTATE)
            .and_then(|_| browser.Initialize(host.0, &rect, None))
            .and_then(|_| browser.FillFromObject(None, EBF_NODROPTARGET))
            .and_then(|_| browser.GetCurrentView())
    }
    .map_err(|err| crate::shell::failed("Could not prepare the search results", err))?;
    let results: IResultsFolder = unsafe { view.GetFolder() }
        .map_err(|err| crate::shell::failed("Could not prepare the search results", err))?;
    let folder: IShellFolder = results
        .cast()
        .map_err(|err| crate::shell::failed("Could not prepare the search results", err))?;
    let mut children = Vec::with_capacity(paths.len());
    for path in paths {
        let item = parse(path)?;
        let mut child = std::ptr::null_mut();
        unsafe { results.AddIDList(item.0, Some(&mut child)) }
            .map_err(|err| crate::shell::failed("Could not prepare the search results", err))?;
        if child.is_null() {
            return Err(windows_error(
                ERROR_FILE_NOT_FOUND,
                "The Shell could not identify a search result",
            ));
        }
        children.push(Pidl(child));
    }
    let ids = children
        .iter()
        .map(|id| id.0.cast_const())
        .collect::<Vec<_>>();
    unsafe { folder.GetUIObjectOf(Default::default(), &ids, None) }
        .map_err(|err| crate::shell::failed("Could not prepare the search results", err))
}

/// Where items are on a disk. Virtual ones have no such place.
pub(crate) fn file_paths(items: &[super::IShellItem]) -> Vec<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    items
        .iter()
        .filter_map(|item| unsafe {
            let name = item
                .GetDisplayName(windows::Win32::UI::Shell::SIGDN_FILESYSPATH)
                .ok()?;
            let path = std::ffi::OsString::from_wide(name.as_wide());
            CoTaskMemFree(Some(name.0.cast()));
            Some(path.into())
        })
        .collect()
}

pub(crate) fn data(paths: &[PathBuf]) -> Result<IDataObject, String> {
    let array = array(paths)?;
    unsafe { array.BindToHandler(None, &BHID_DataObject) }.map_err(|err| err.to_string())
}

/// A menu may show a disabled command. Its presence alone never authorizes
/// invoking it, and absence should not create a row that Windows omitted.
#[derive(Debug)]
pub(crate) struct Verb {
    pub name: String,
    pub enabled: bool,
}

impl Verb {
    fn enabled_name(self) -> Option<String> {
        self.enabled.then_some(self.name)
    }
}

/// Numeric command IDs only have meaning for the specific popup that supplied
/// their canonical names. Keep both alive through the invocation.
struct Commands {
    handler: IContextMenu,
    popup: windows::Win32::UI::WindowsAndMessaging::HMENU,
}

impl Drop for Commands {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyMenu(self.popup);
        }
    }
}

impl Commands {
    fn load(handler: IContextMenu) -> Result<Self, String> {
        Self::load_with(handler, windows::Win32::UI::Shell::CMF_EXPLORE)
            .map_err(|err| err.to_string())
    }

    fn load_with(handler: IContextMenu, flags: u32) -> windows::core::Result<Self> {
        use windows::Win32::UI::WindowsAndMessaging::CreatePopupMenu;
        let popup = unsafe { CreatePopupMenu() }?;
        let result = Self { handler, popup };
        unsafe { result.handler.QueryContextMenu(popup, 0, 1, 0x7fff, flags) }.ok()?;
        Ok(result)
    }

    fn command(&self, name: &str) -> Option<usize> {
        self.verbs()
            .find_map(|(offset, verb)| verb.eq_ignore_ascii_case(name).then_some(offset))
    }

    /// What a double-click does, which Windows sets in bold. It may have no name.
    fn default(&self) -> Option<usize> {
        use windows::Win32::UI::WindowsAndMessaging::{GMDI_USEDISABLED, GetMenuDefaultItem};
        let id = unsafe { GetMenuDefaultItem(self.popup, 0, GMDI_USEDISABLED) };
        (1..=0x7fff).contains(&id).then(|| (id - 1) as usize)
    }

    fn verbs(&self) -> impl Iterator<Item = (usize, String)> + '_ {
        self.verbs_in(self.popup)
    }
    fn verbs_in(
        &self,
        popup: windows::Win32::UI::WindowsAndMessaging::HMENU,
    ) -> impl Iterator<Item = (usize, String)> + '_ {
        self.rows_in(popup)
            .filter_map(|(offset, verb)| verb.enabled_name().map(|name| (offset, name)))
    }

    fn rows_in(
        &self,
        popup: windows::Win32::UI::WindowsAndMessaging::HMENU,
    ) -> impl Iterator<Item = (usize, Verb)> + '_ {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetMenuItemCount, GetMenuItemID, GetMenuState, MF_BYPOSITION, MF_DISABLED, MF_GRAYED,
        };
        let count = unsafe { GetMenuItemCount(Some(popup)) };
        (0..count).filter_map(move |index| {
            let id = unsafe { GetMenuItemID(popup, index) };
            if !(1..=0x7fff).contains(&id) {
                return None;
            }
            let state = unsafe { GetMenuState(popup, index as u32, MF_BYPOSITION) };
            if state == u32::MAX {
                return None;
            }
            let enabled = state & (MF_DISABLED.0 | MF_GRAYED.0) == 0;
            let offset = (id - 1) as usize;
            command_name(&self.handler, offset).map(|name| (offset, Verb { name, enabled }))
        })
    }
}

pub(crate) fn command_name(handler: &IContextMenu, offset: usize) -> Option<String> {
    use windows::Win32::UI::Shell::{GCS_VERBA, GCS_VERBW};
    let mut text = [0u16; 256];
    let result = unsafe {
        handler.GetCommandString(
            offset,
            GCS_VERBW,
            None,
            windows::core::PSTR(text.as_mut_ptr().cast()),
            text.len() as u32,
        )
    };
    if result.is_ok()
        && let Some(len) = text.iter().position(|ch| *ch == 0).filter(|n| *n != 0)
    {
        return Some(String::from_utf16_lossy(&text[..len]));
    }
    let mut ansi = [0u8; 256];
    if unsafe {
        handler.GetCommandString(
            offset,
            GCS_VERBA,
            None,
            windows::core::PSTR(ansi.as_mut_ptr()),
            ansi.len() as u32,
        )
    }
    .is_ok()
        && let Some(len) = ansi.iter().position(|ch| *ch == 0)
        && len != 0
    {
        return Some(String::from_utf8_lossy(&ansi[..len]).into_owned());
    }
    None
}

pub(crate) enum VerbSet {
    /// Navigation and namespace commands depend on the Shell folder itself.
    All,
    Selection {
        folder: bool,
    },
}

pub(crate) fn menu_verbs(paths: &[PathBuf], requested: VerbSet) -> Vec<Verb> {
    let Ok(_apt) = super::Apartment::ole() else {
        return Vec::new();
    };
    if let VerbSet::Selection { folder } = requested
        && let Some(verbs) = states::selection(paths, folder)
    {
        return verbs;
    }
    let Ok(menu) = context(paths).and_then(Commands::load) else {
        return Vec::new();
    };
    menu.rows_in(menu.popup).map(|(_, verb)| verb).collect()
}

pub(crate) fn invoke(
    paths: &[PathBuf],
    name: &str,
    owner: Option<windows::Win32::Foundation::HWND>,
) -> Result<(), String> {
    invoke_context(context(paths)?, name, owner)
}

/// How long Windows has to finish what it does with an archive.
pub(super) const EXTRACTION: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// A count of the threads the Shell started for this one, such as that of a Properties sheet.
/// The Shell holds a reference on it for each until that thread ends.
struct Helpers {
    count: Box<i32>,
    own: Option<windows::core::IUnknown>,
}

impl Helpers {
    fn new() -> Self {
        use windows::Win32::UI::Shell::{SHCreateThreadRef, SHSetThreadRef};
        let mut count = Box::new(0);
        let mut own = None;
        unsafe {
            if SHCreateThreadRef(&mut *count, &mut own).is_ok() {
                let _ = SHSetThreadRef(own.as_ref());
            }
        }
        Self { count, own }
    }

    fn busy(&self) -> bool {
        // Other threads change the count that this box only lends them.
        unsafe { std::ptr::read_volatile(&*self.count) > 0 }
    }

    /// Handles messages until the last of them has ended.
    fn wait(mut self) {
        let _ =
            unsafe { windows::Win32::UI::Shell::SHSetThreadRef(None::<&windows::core::IUnknown>) };
        drop(self.own.take());
        // A dialog takes a moment to come up. From then on it is seen to be open.
        let shown = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while self.busy() || std::time::Instant::now() < shown {
            handle_messages(std::time::Duration::from_millis(100));
        }
    }
}

/// Runs a command that can go on on threads of its own, which read what it was given from this
/// one. A Properties sheet does, for as long as it is open. Nothing waits for that.
pub(crate) fn invoke_and_stay(
    paths: Vec<PathBuf>,
    name: String,
    owner: Option<windows::Win32::Foundation::HWND>,
) -> Result<(), String> {
    run_and_stay(owner, move |owner| invoke(&paths, &name, owner))
}

/// Opens a selection as Explorer does: the first item, which has the focus, decides which
/// command it is, and Windows hands that command everything that is selected or starts it for
/// each. Where the command does not take them, nothing happens and nothing is said.
pub(super) fn open_selection(
    paths: Vec<PathBuf>,
    owner: Option<windows::Win32::Foundation::HWND>,
) -> Result<(), String> {
    use windows::Win32::Foundation::ERROR_NO_ASSOCIATION;
    run_and_stay(owner, move |owner| {
        // This leaves other programs' extensions out, none of which can be what opens a file.
        let flags = windows::Win32::UI::Shell::CMF_DEFAULTONLY;
        let commands = match Commands::load_with(context(&paths)?, flags) {
            // No command takes them all.
            Err(err) if err.code() == ERROR_NO_ASSOCIATION.to_hresult() => return Ok(()),
            commands => commands.map_err(|err| err.to_string())?,
        };
        match commands.default() {
            Some(offset) => invoke_command(&commands, offset, owner),
            None => Ok(()),
        }
    })
}

/// Does something that can open a window of Windows' own, on a thread that stays with it until
/// it closes. Nothing waits for that but the end of the process.
pub(crate) fn run_and_stay(
    owner: Option<windows::Win32::Foundation::HWND>,
    work: impl FnOnce(Option<windows::Win32::Foundation::HWND>) -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    let owner = owner.map(|handle| handle.0 as usize);
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("rsexplorer-command".into())
        .spawn(move || {
            let owner = owner.map(|handle| windows::Win32::Foundation::HWND(handle as _));
            let _apartment = match super::Apartment::ole() {
                Ok(apartment) => apartment,
                Err(error) => {
                    let _ = send.send(Err(error));
                    return;
                }
            };
            // A Properties sheet stays when the window it came from closes.
            let _running = Running::start();
            let helpers = Helpers::new();
            let _ = send.send(work(owner));
            helpers.wait();
        })
        .map_err(|error| error.to_string())?;
    receive.recv().unwrap_or_else(|_| {
        Err(windows_error(
            ERROR_CAN_NOT_COMPLETE,
            "The thread running a command stopped",
        ))
    })
}

/// Asks for something that Windows goes on with after it has answered. It gives up without a
/// word if the thread that asked, or what it was asked through, is gone by then, and does not
/// say when it is done. So both are kept for `time`, as long as it could need, on a thread that
/// nothing waits for.
pub(super) fn ask_and_stay<T: Send + 'static, K>(
    name: &str,
    time: std::time::Duration,
    work: impl FnOnce() -> Result<(T, K), String> + Send + 'static,
) -> Result<T, String> {
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let _apartment = match super::Apartment::ole() {
                Ok(apartment) => apartment,
                Err(error) => {
                    let _ = send.send(Err(error));
                    return;
                }
            };
            let running = Running::start();
            match work() {
                Ok((answer, _kept)) => {
                    let _ = send.send(Ok(answer));
                    // Nobody says when it is done, so the process cannot stay for all of it.
                    let first = time.min(std::time::Duration::from_secs(60));
                    handle_messages(first);
                    drop(running);
                    handle_messages(time - first);
                }
                Err(error) => {
                    let _ = send.send(Err(error));
                }
            }
        })
        .map_err(|error| error.to_string())?;
    receive.recv().unwrap_or_else(|_| {
        Err(windows_error(
            ERROR_CAN_NOT_COMPLETE,
            "The thread waiting for Windows stopped",
        ))
    })
}

/// Opens things inside archives, as a double-click does in Explorer. Windows takes each out of
/// its archive after the command has returned.
pub(super) fn open_members(
    paths: Vec<PathBuf>,
    owner: Option<windows::Win32::Foundation::HWND>,
) -> Result<(), String> {
    let owner = owner.map(|handle| handle.0 as usize);
    ask_and_stay("rsexplorer-archive", EXTRACTION, move || {
        let owner = owner.map(|handle| windows::Win32::Foundation::HWND(handle as _));
        let opened = paths
            .iter()
            .map(|path| open_default(path, owner))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(((), opened))
    })
}

pub(super) fn handle_messages(time: std::time::Duration) {
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
        PeekMessageW, QS_ALLINPUT, TranslateMessage,
    };
    let start = std::time::Instant::now();
    let mut message = MSG::default();
    while let Some(left) = time.checked_sub(start.elapsed()) {
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            let wait = left.as_millis().max(1) as u32;
            MsgWaitForMultipleObjectsEx(None, wait, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
    }
}

/// Returns the menu the command came from, which is still at work.
fn open_default(
    path: &Path,
    owner: Option<windows::Win32::Foundation::HWND>,
) -> Result<Commands, String> {
    let commands = Commands::load(context(&[path.to_owned()])?)?;
    let offset = commands.default().ok_or_else(|| {
        windows_error(
            ERROR_NO_ASSOCIATION,
            "Windows has no default command for this item",
        )
    })?;
    invoke_command(&commands, offset, owner)?;
    Ok(commands)
}

#[cfg(test)]
pub(super) fn opens(path: &Path) -> bool {
    context(&[path.to_owned()])
        .and_then(Commands::load)
        .is_ok_and(|commands| commands.default().is_some())
}

pub(crate) fn has_command(handler: IContextMenu, name: &str) -> bool {
    Commands::load(handler)
        .ok()
        .is_some_and(|commands| commands.command(name).is_some())
}

pub(crate) fn invoke_context(
    handler: IContextMenu,
    name: &str,
    owner: Option<windows::Win32::Foundation::HWND>,
) -> Result<(), String> {
    let commands = Commands::load(handler)?;
    let offset = commands.command(name).ok_or_else(|| {
        windows_error(
            ERROR_NOT_SUPPORTED,
            "Windows does not offer that command for this selection",
        )
    })?;
    invoke_command(&commands, offset, owner)
}

fn invoke_command(
    commands: &Commands,
    offset: usize,
    owner: Option<windows::Win32::Foundation::HWND>,
) -> Result<(), String> {
    use windows::Win32::UI::{
        Shell::{CMINVOKECOMMANDINFO, SEE_MASK_NOASYNC},
        WindowsAndMessaging::SW_SHOWNORMAL,
    };
    let info = CMINVOKECOMMANDINFO {
        cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
        hwnd: owner.unwrap_or_default(),
        lpVerb: windows::core::PCSTR(offset as *const u8),
        fMask: SEE_MASK_NOASYNC,
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { commands.handler.InvokeCommand(&info) }.map_err(|err| err.to_string())
}

struct NewMenu {
    commands: Commands,
    submenu: windows::Win32::UI::WindowsAndMessaging::HMENU,
}

impl NewMenu {
    fn load(folder: &Path) -> Result<Self, String> {
        use windows::{
            Win32::{
                Foundation::{LPARAM, WPARAM},
                System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
                UI::{
                    Shell::{CLSID_NewMenu, IContextMenu2, IShellExtInit},
                    WindowsAndMessaging::{GetSubMenu, WM_INITMENUPOPUP},
                },
            },
            core::Interface,
        };
        let id = parse(folder)?;
        let init: IShellExtInit =
            unsafe { CoCreateInstance(&CLSID_NewMenu, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| e.to_string())?;
        unsafe { init.Initialize(Some(id.0), None, None) }.map_err(|e| e.to_string())?;
        let commands = Commands::load(init.cast().map_err(|e| e.to_string())?)?;
        let submenu = unsafe { GetSubMenu(commands.popup, 0) };
        if submenu.is_invalid() {
            return Err(windows_error(
                ERROR_CAN_NOT_COMPLETE,
                "The Windows New menu is unavailable",
            ));
        }
        let handler: IContextMenu2 = init.cast().map_err(|e| e.to_string())?;
        // The submenu is populated on demand. Windows owns the submenu and
        // destroys it with the root HMENU held by Commands.
        unsafe { handler.HandleMenuMsg(WM_INITMENUPOPUP, WPARAM(submenu.0 as usize), LPARAM(0)) }
            .map_err(|e| e.to_string())?;
        Ok(Self { commands, submenu })
    }

    fn entries(&self) -> impl Iterator<Item = (usize, String, String)> + '_ {
        use windows::Win32::UI::WindowsAndMessaging::{GetMenuStringW, MF_BYCOMMAND};
        self.commands
            .verbs_in(self.submenu)
            .filter_map(|(offset, verb)| {
                let mut text = [0u16; 512];
                let n = unsafe {
                    GetMenuStringW(
                        self.submenu,
                        offset as u32 + 1,
                        Some(&mut text),
                        MF_BYCOMMAND,
                    )
                };
                if n <= 0 {
                    return None;
                }
                let (label, _) =
                    crate::locale::plain_label(&String::from_utf16_lossy(&text[..n as usize]));
                Some((offset, verb, label))
            })
    }
}

pub(super) fn new_entries(folder: &Path) -> Result<Vec<(String, String)>, String> {
    let menu = NewMenu::load(folder)?;
    Ok(menu
        .entries()
        .map(|(_, verb, label)| (verb, label))
        .collect())
}

pub(super) fn invoke_new(
    folder: &Path,
    verb: &str,
    owner: Option<windows::Win32::Foundation::HWND>,
) -> Result<(), String> {
    // Re-query the current directory. Never dispatch a saved ordinal or infer
    // the handler from its localized name, which can be shared by two types.
    let menu = NewMenu::load(folder)?;
    let offset = menu
        .entries()
        .find(|(_, id, _)| id.eq_ignore_ascii_case(verb))
        .ok_or_else(|| {
            windows_error(
                ERROR_NOT_SUPPORTED,
                "That item type is no longer available in this folder",
            )
        })?
        .0;
    invoke_command(&menu.commands, offset, owner)
}

#[cfg(test)]
mod clipboard_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Shell::{SHCreateShellItemArrayFromDataObject, SICHINT_CANONICAL};

    #[test]
    fn disabled_commands_have_no_invocable_name() {
        for enabled in [true, false] {
            let verb = Verb {
                name: "MakeAvailableOnline".into(),
                enabled,
            };
            assert_eq!(verb.enabled_name().is_some(), enabled);
        }
    }

    #[test]
    #[ignore = "Read-only inventory of optional Windows Shell verbs on this host"]
    fn local_menu_capabilities() {
        let _apt = crate::shell::Apartment::ole().unwrap();
        for item in [
            PathBuf::from(crate::places_tree::THIS_PC_PLACE),
            PathBuf::from(crate::listing::NETWORK_PLACE),
            std::env::current_dir().unwrap(),
            std::env::current_dir().unwrap().join("Cargo.toml"),
        ] {
            let menu = context(&[item]).and_then(Commands::load).unwrap();
            let verbs = menu.verbs().collect::<Vec<_>>();
            assert!(
                verbs
                    .iter()
                    .any(|(_, name)| name.eq_ignore_ascii_case("properties"))
            );
            for (offset, name) in verbs {
                assert!(offset < 0x7fff && !name.is_empty());
            }
        }
    }
    #[test]
    fn multi_folder_selection_and_read_only_menu_query() {
        let _apartment = crate::shell::Apartment::ole().unwrap();
        let base = std::env::temp_dir().join(format!(
            "rsexplorer-menu-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                for item in ["item.png", "sub\\item.png"] {
                    let _ = std::fs::remove_file(self.0.join(item));
                }
                let _ = std::fs::remove_dir(self.0.join("sub"));
                let _ = std::fs::remove_dir(&self.0);
            }
        }
        std::fs::create_dir(&base).unwrap();
        let _scratch = Scratch(base.clone());
        std::fs::create_dir(base.join("sub")).unwrap();
        let paths = [base.join("item.png"), base.join("sub").join("item.png")];
        for path in &paths {
            image::RgbaImage::new(2, 4).save(path).unwrap();
        }
        let siblings = Siblings::default();
        for path in [&paths[0], &paths[1], &paths[1], &paths[0]] {
            let full = crate::shell::shell_item(path).unwrap();
            let relative = siblings.item(path).unwrap();
            assert_eq!(
                unsafe { full.Compare(&relative, SICHINT_CANONICAL.0 as u32) }.unwrap(),
                0
            );
        }
        let array = array(&paths).unwrap();
        assert_eq!(unsafe { array.GetCount().unwrap() }, 2);
        let data = data(&paths).unwrap();
        let actual: IShellItemArray =
            unsafe { SHCreateShellItemArrayFromDataObject(&data) }.unwrap();
        assert_eq!(unsafe { actual.GetCount().unwrap() }, 2);
        for i in 0..2 {
            let original = unsafe { array.GetItemAt(i) }.unwrap();
            let current = unsafe { actual.GetItemAt(i) }.unwrap();
            assert_eq!(
                unsafe { original.Compare(&current, SICHINT_CANONICAL.0 as u32) }.unwrap(),
                0
            );
        }
        for target in [&paths[..1], &paths[..]] {
            let menu = Commands::load(context(target).unwrap()).unwrap();
            assert!(menu.command("properties").is_some());
            assert!(menu.command("invalid-verb").is_none());
        }
    }
}
