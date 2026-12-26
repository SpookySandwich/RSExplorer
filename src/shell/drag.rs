//! Native file drags. Keep the Shell data object intact, including virtual
//! files, preferred effects, progress UI and the right-button drop menu.
//! Only the hit test and the hover indicator belong to the application.

use super::pins::Gap;
use std::{
    cell::{Cell, OnceCell},
    path::{Path, PathBuf},
    sync::Arc,
};
use windows::{
    Win32::{
        Foundation::{E_POINTER, HWND, POINT, POINTL},
        Graphics::Gdi::ScreenToClient,
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IDataObject},
            Ole::{
                DROPEFFECT, DROPEFFECT_LINK, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl,
                RegisterDragDrop, RevokeDragDrop,
            },
            SystemServices::{
                MODIFIERKEYS_FLAGS, SFGAO_CANCOPY, SFGAO_CANLINK, SFGAO_CANMOVE, SFGAO_FOLDER,
                SFGAO_STREAM,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, GetCapture, ReleaseCapture, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON,
            },
            Shell::{
                BHID_DataObject, BHID_SFObject, BHID_SFUIObject, CLSID_DragDropHelper,
                IDataObjectAsyncCapability, IDropTargetHelper, IShellFolder, IShellItemArray,
                SHCreateShellItemArrayFromDataObject, SHDoDragDrop, SIATTRIBFLAGS_AND,
            },
        },
    },
    core::{Interface, Ref, Result, implement},
};

use super::running;

/// A posted or stale mouse message must never be able to initiate a system
/// drag. Only the window that captured this physical press can hand it off.
pub(crate) fn captured(owner: isize, right: bool) -> bool {
    let key = if right { VK_RBUTTON } else { VK_LBUTTON };
    unsafe {
        owner != 0
            && GetCapture() == HWND(owner as _)
            && GetAsyncKeyState(key.0 as i32) < 0
            && GetAsyncKeyState(VK_ESCAPE.0 as i32) >= 0
    }
}

/// A namespace may offer fewer effects than its resolved filesystem path.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Access {
    #[default]
    CopyOrLink,
    Transfer,
    /// What is in an archive. Only its own folder knows what may be done with it, so Windows
    /// has the drag from the start.
    Shell,
}
fn payload(paths: &[PathBuf], access: Access) -> Option<(IDataObject, DROPEFFECT)> {
    let array = super::items::array(paths).ok()?;
    let mut offered = SFGAO_CANCOPY | SFGAO_CANLINK;
    if access != Access::CopyOrLink {
        offered |= SFGAO_CANMOVE;
    }
    let allowed = unsafe { array.GetAttributes(SIATTRIBFLAGS_AND, offered) }.ok()?;
    // The Shell defines these three attribute bits to match DROPEFFECT.
    let effects = DROPEFFECT(allowed.0 & offered.0);
    if effects == DROPEFFECT_NONE {
        return None;
    }
    let data: IDataObject = unsafe { array.BindToHandler(None, &BHID_DataObject) }.ok()?;
    // As from Explorer, a long copy goes on after the drop instead of holding up the window.
    if let Ok(later) = data.cast::<IDataObjectAsyncCapability>() {
        let _ = unsafe { later.SetAsyncMode(true) };
    }
    Some((data, effects))
}

/// Called on the owning STA after returning from the pointer callback. OLE
/// runs a nested loop and may enter another RSExplorer window synchronously.
pub(crate) fn start(owner: isize, paths: &[PathBuf], right: bool, access: Access) {
    if !captured(owner, right) {
        return;
    }
    let payload = payload(paths, access);
    if !captured(owner, right) {
        return;
    }
    unsafe {
        if ReleaseCapture().is_ok()
            && let Some((data, effects)) = payload
        {
            // The receiving Shell target owns the operation. In particular,
            // DROPEFFECT_MOVE isn't permission for us to delete anything.
            let _ = SHDoDragDrop(Some(HWND(owner as _)), &data, None, effects);
            running::dropped(&data);
        }
    }
}

/// What a drop would go to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Onto {
    /// A folder, a place of the Shell or a file that takes files. Its own target decides.
    Item(Arc<Path>),
    /// Between two pins, which takes folders.
    Pins(Gap),
}

pub(crate) enum Event {
    /// Client coordinates, in physical pixels.
    Hit {
        x: i32,
        y: i32,
        enter: bool,
    },
    Highlight(Option<Arc<Path>>),
    Pin(Vec<PathBuf>, Gap),
    Exit,
}

type HitTest = Box<dyn Fn(Event) -> Option<Onto>>;

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_TARGET:Cell<Option<IDropTarget>>=const{Cell::new(None)};
}

pub(crate) fn register(owner: isize, hit: impl Fn(Event) -> Option<Onto> + 'static) -> Result<()> {
    let hwnd = HWND(owner as _);
    let target: IDropTarget = Target::new(hwnd, Box::new(hit)).into();
    // GPUI installs a CF_HDROP-only default on creation and calls
    // RevokeDragDrop on destruction. Replace the one registration in between.
    unsafe {
        RevokeDragDrop(hwnd)?;
        RegisterDragDrop(hwnd, &target)?;
    }
    #[cfg(test)]
    TEST_TARGET.set(Some(target));
    Ok(())
}

pub(super) fn folder_target(owner: HWND, path: &Path) -> Option<IDropTarget> {
    // Libraries makes a library of a folder that is dropped there. The files it keeps them in
    // are in an ordinary folder, which would only copy it.
    let item = if super::items::name(path).is_some() {
        let id = super::items::parse(path).ok()?;
        unsafe { windows::Win32::UI::Shell::SHCreateItemFromIDList(id.0) }.ok()?
    } else if !path.is_absolute() {
        return None;
    } else {
        super::shell_item(path).ok()?
    };
    unsafe {
        let folder: Option<IShellFolder> = item.BindToHandler(None, &BHID_SFObject).ok();
        match folder {
            Some(folder) => folder.CreateViewObject(owner).ok(),
            // A program, a script or a shortcut has a target of its own.
            None => item.BindToHandler(None, &BHID_SFUIObject).ok(),
        }
    }
}

/// The keys that are held as the button is let go.
#[derive(Clone, Copy, Default)]
pub(crate) struct Held {
    pub control: bool,
    pub shift: bool,
    pub alt: bool,
}

/// Lets go of files that were held with the right button inside one of our windows. Windows asks
/// what to do with them, in the menu it and other programs have for that place, and does it.
/// `at` is in physical pixels of the window. Called on the window's own STA, outside any event,
/// for the menu runs a nested loop.
pub(crate) fn drop_right(
    owner: isize,
    paths: &[PathBuf],
    access: Access,
    destination: &Path,
    at: (i32, i32),
    held: Held,
) {
    use windows::Win32::{
        Graphics::Gdi::ClientToScreen,
        System::SystemServices::{MK_CONTROL, MK_RBUTTON, MK_SHIFT},
        UI::WindowsAndMessaging::IsWindow,
    };
    /// Not among the flags of the metadata.
    const MK_ALT: MODIFIERKEYS_FLAGS = MODIFIERKEYS_FLAGS(0x20);
    let owner = HWND(owner as _);
    if !unsafe { IsWindow(Some(owner)) }.as_bool()
        || super::capture::allow_operation("File operation").is_err()
    {
        return;
    }
    let Some((data, allowed)) = payload(paths, access) else {
        return;
    };
    let Some(target) = folder_target(owner, destination) else {
        return;
    };
    let mut keys = MODIFIERKEYS_FLAGS(0);
    for (down, flag) in [
        (held.control, MK_CONTROL),
        (held.shift, MK_SHIFT),
        (held.alt, MK_ALT),
    ] {
        if down {
            keys |= flag;
        }
    }
    let mut point = POINT { x: at.0, y: at.1 };
    let _ = unsafe { ClientToScreen(owner, &mut point) };
    let point = POINTL {
        x: point.x,
        y: point.y,
    };
    unsafe {
        let mut effect = allowed;
        // The target remembers the button from here. It is up again at the drop.
        if target
            .DragEnter(&data, keys | MK_RBUTTON, point, &mut effect)
            .is_err()
        {
            return;
        }
        if effect & allowed == DROPEFFECT_NONE {
            let _ = target.DragLeave();
            return;
        }
        effect = allowed;
        let _ = target.Drop(&data, keys, point, &mut effect);
    }
    running::dropped(&data);
}

/// Starts a program with files, the way dropping them on it does in Explorer.
pub(super) fn open_with(
    paths: Vec<PathBuf>,
    program: PathBuf,
    owner: Option<HWND>,
) -> std::result::Result<(), String> {
    use windows::Win32::{
        Foundation::{ERROR_NOT_SUPPORTED, POINTL},
        System::{
            Ole::{DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE},
            SystemServices::MK_LBUTTON,
        },
    };
    super::require_items(&paths)?;
    let owner = owner.map(|handle| handle.0 as usize);
    let time = std::time::Duration::from_secs(30);
    super::items::ask_and_stay("rsexplorer-open-with", time, move || {
        let owner = HWND(owner.unwrap_or_default() as *mut _);
        let failed = |error| super::shell_error("Could not open the files", error);
        let refused = || {
            super::windows_error(
                ERROR_NOT_SUPPORTED,
                "This program does not take these files",
            )
        };
        let data = super::items::data(&paths)?;
        let target = folder_target(owner, &program).ok_or_else(refused)?;
        let all = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
        let (keys, at) = (MK_LBUTTON, POINTL::default());
        let mut offered = all;
        unsafe { target.DragEnter(&data, keys, at, &mut offered) }.map_err(failed)?;
        if offered == DROPEFFECT_NONE {
            let _ = unsafe { target.DragLeave() };
            return Err(refused());
        }
        let mut result = all;
        unsafe { target.Drop(&data, keys, at, &mut result) }.map_err(failed)?;
        Ok(((), (target, data)))
    })
}

struct Session {
    data: IDataObject,
    onto: Option<Onto>,
    folder: Option<IDropTarget>,
    folders: OnceCell<Vec<PathBuf>>,
    highlight: Option<Arc<Path>>,
}

impl Session {
    fn new(data: &IDataObject) -> Self {
        Self {
            data: data.clone(),
            onto: None,
            folder: None,
            folders: OnceCell::new(),
            highlight: None,
        }
    }

    fn leave(&mut self) {
        if let Some(folder) = self.folder.take() {
            unsafe {
                let _ = folder.DragLeave();
            }
        }
    }

    /// The folders that are dragged, or none if anything else is with them.
    fn folders(&self) -> &[PathBuf] {
        self.folders.get_or_init(|| {
            let folders = || unsafe {
                let items: IShellItemArray = SHCreateShellItemArrayFromDataObject(&self.data)?;
                items
                    .GetAttributes(SIATTRIBFLAGS_AND, SFGAO_FOLDER | SFGAO_STREAM)
                    .map(|found| (found & (SFGAO_FOLDER | SFGAO_STREAM)) == SFGAO_FOLDER)?
                    .then(|| {
                        (0..items.GetCount()?)
                            .map(|index| items.GetItemAt(index))
                            .collect::<Result<Vec<_>>>()
                    })
                    .transpose()
            };
            let folders = folders().ok().flatten().unwrap_or_default();
            super::parsing_paths(&folders)
                .into_iter()
                .map(|path| {
                    let place = path.to_str().and_then(crate::listing::namespace_path);
                    place.map(PathBuf::from).unwrap_or(path)
                })
                .collect()
        })
    }

    fn update(
        &mut self,
        owner: HWND,
        onto: Option<Onto>,
        keys: MODIFIERKEYS_FLAGS,
        pt: POINTL,
        allowed: DROPEFFECT,
    ) -> DROPEFFECT {
        let enter = self.onto != onto;
        if enter {
            self.leave();
            self.folder = match &onto {
                Some(Onto::Item(path)) => folder_target(owner, path),
                _ => None,
            };
            self.onto = onto;
        }
        if matches!(self.onto, Some(Onto::Pins(_))) && !self.folders().is_empty() {
            return DROPEFFECT_LINK & allowed;
        }
        let Some(folder) = self.folder.as_ref() else {
            return DROPEFFECT_NONE;
        };
        let mut effect = allowed;
        let answer = unsafe {
            if enter {
                folder.DragEnter(&self.data, keys, pt, &mut effect)
            } else {
                folder.DragOver(keys, pt, &mut effect)
            }
        };
        if answer.is_err() {
            self.leave();
            return DROPEFFECT_NONE;
        }
        effect & allowed
    }
}

#[implement(IDropTarget)]
struct Target {
    hwnd: HWND,
    hit: HitTest,
    // A Shell extension may pump messages. Take the session out while we
    // invoke it so a nested call cannot borrow or submit the same drag twice.
    session: Cell<Option<Session>>,
    helper: OnceCell<Option<IDropTargetHelper>>,
}

impl Target {
    fn new(hwnd: HWND, hit: HitTest) -> Self {
        Self {
            hwnd,
            hit,
            session: Cell::new(None),
            helper: OnceCell::new(),
        }
    }

    fn image(&self) -> Option<&IDropTargetHelper> {
        self.helper
            .get_or_init(|| unsafe {
                CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok()
            })
            .as_ref()
    }

    fn track(
        &self,
        session: &mut Session,
        keys: MODIFIERKEYS_FLAGS,
        pt: POINTL,
        allowed: DROPEFFECT,
        enter: bool,
    ) -> DROPEFFECT {
        let mut client = screen(pt);
        let destination = if unsafe { ScreenToClient(self.hwnd, &mut client) }.as_bool() {
            (self.hit)(Event::Hit {
                x: client.x,
                y: client.y,
                enter,
            })
        } else {
            None
        };
        let effect = session.update(self.hwnd, destination, keys, pt, allowed);
        let highlight = match &session.onto {
            Some(Onto::Item(path)) if effect != DROPEFFECT_NONE => Some(path.clone()),
            _ => None,
        };
        if session.highlight != highlight {
            (self.hit)(Event::Highlight(highlight.clone()));
            session.highlight = highlight;
        }
        effect
    }

    fn exit(&self) {
        if let Some(mut session) = self.session.take() {
            session.leave();
            if let Some(image) = self.image() {
                unsafe {
                    let _ = image.DragLeave();
                }
            }
            (self.hit)(Event::Exit);
        }
    }
}

fn screen(pt: POINTL) -> POINT {
    POINT { x: pt.x, y: pt.y }
}

#[allow(non_snake_case)]
impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        out: *mut DROPEFFECT,
    ) -> Result<()> {
        self.exit();
        let result = unsafe { out.as_mut() }.ok_or(E_POINTER)?;
        let allowed = std::mem::replace(result, DROPEFFECT_NONE);
        let data = data.ok()?;
        let mut session = Session::new(data);
        *result = self.track(&mut session, keys, *pt, allowed, true);
        if let Some(image) = self.image() {
            unsafe {
                let _ = image.DragEnter(self.hwnd, data, &screen(*pt), *result);
            }
        }
        self.session.set(Some(session));
        Ok(())
    }
    fn DragOver(&self, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, out: *mut DROPEFFECT) -> Result<()> {
        let result = unsafe { out.as_mut() }.ok_or(E_POINTER)?;
        let allowed = std::mem::replace(result, DROPEFFECT_NONE);
        if let Some(mut session) = self.session.take() {
            *result = self.track(&mut session, keys, *pt, allowed, false);
            if let Some(image) = self.image() {
                unsafe {
                    let _ = image.DragOver(&screen(*pt), *result);
                }
            }
            self.session.set(Some(session));
        }
        Ok(())
    }
    fn DragLeave(&self) -> Result<()> {
        self.exit();
        Ok(())
    }
    fn Drop(
        &self,
        data: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        out: *mut DROPEFFECT,
    ) -> Result<()> {
        let result = unsafe { out.as_mut() }.ok_or(E_POINTER)?;
        let allowed = std::mem::replace(result, DROPEFFECT_NONE);
        let Some(mut session) = self.session.take() else {
            return Ok(());
        };
        // Do not transfer to a different folder if the layout changed under a
        // stationary pointer between the last DragOver and button release.
        let mut client = screen(*pt);
        let still_over = unsafe { ScreenToClient(self.hwnd, &mut client) }.as_bool()
            && session.onto.is_some()
            && session.onto
                == (self.hit)(Event::Hit {
                    x: client.x,
                    y: client.y,
                    enter: false,
                });
        if still_over
            && let Some(Onto::Pins(gap)) = session.onto.clone()
            && !session.folders().is_empty()
        {
            (self.hit)(Event::Pin(session.folders().to_vec(), gap));
            *result = DROPEFFECT_LINK & allowed;
        }
        (self.hit)(Event::Exit);
        if still_over
            && let Ok(data) = data.ok()
            && let Some(folder) = session.folder.take()
        {
            let mut effect = allowed;
            if unsafe { folder.Drop(data, keys, *pt, &mut effect) }.is_ok() {
                *result = effect & allowed;
            }
            running::dropped(data);
            if let Some(image) = self.image() {
                unsafe {
                    let _ = image.Drop(data, &screen(*pt), *result);
                }
            }
        } else {
            session.leave();
            if let Some(image) = self.image() {
                unsafe {
                    let _ = image.DragLeave();
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Access, Onto, Session, payload};
    use std::{fs, path::PathBuf, sync::Arc};
    use windows::Win32::{
        Foundation::{HWND, POINTL},
        System::{
            Ole::{DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE},
            SystemServices::{MK_CONTROL, MK_LBUTTON, MK_SHIFT},
        },
    };

    #[test]
    fn shell_negotiates_effects_as_the_pointer_and_modifiers_change() {
        let _sta = crate::shell::Apartment::ole().unwrap();
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let root = std::env::temp_dir().join(format!("rsexplorer-drag-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let root = Scratch(root);
        let file = root.0.join("Sample Ω.txt");
        let folder = root.0.join("Drop here");
        fs::create_dir(&folder).unwrap();
        fs::write(&file, "unchanged").unwrap();
        let (_, recent) = payload(std::slice::from_ref(&file), Access::CopyOrLink).unwrap();
        assert_eq!(recent, DROPEFFECT_COPY | DROPEFFECT_LINK);
        let (data, allowed) = payload(std::slice::from_ref(&file), Access::Transfer).unwrap();
        assert_eq!(allowed, DROPEFFECT_MOVE | DROPEFFECT_COPY | DROPEFFECT_LINK);
        let mut drag = Session::new(&data);
        let folder = Arc::from(folder);
        let mut over = |path: Option<Arc<std::path::Path>>, keys, offered| {
            let onto = path.map(Onto::Item);
            drag.update(HWND::default(), onto, keys, POINTL::default(), offered)
        };
        assert_eq!(over(None, MK_LBUTTON, allowed), DROPEFFECT_NONE);
        assert_eq!(
            over(Some(Arc::clone(&folder)), MK_LBUTTON, allowed),
            DROPEFFECT_MOVE
        );
        assert_eq!(
            over(Some(Arc::clone(&folder)), MK_LBUTTON | MK_CONTROL, allowed),
            DROPEFFECT_COPY
        );
        assert_eq!(
            over(
                Some(Arc::clone(&folder)),
                MK_LBUTTON | MK_CONTROL | MK_SHIFT,
                allowed
            ),
            DROPEFFECT_LINK
        );
        assert_eq!(
            over(Some(Arc::clone(&folder)), MK_LBUTTON, DROPEFFECT_COPY),
            DROPEFFECT_COPY
        );
        assert_eq!(over(None, MK_LBUTTON, allowed), DROPEFFECT_NONE);
        assert_eq!(
            over(Some(Arc::from(file.clone())), MK_LBUTTON, allowed),
            DROPEFFECT_NONE
        );
        assert_eq!(
            over(Some(Arc::clone(&folder)), MK_LBUTTON | MK_SHIFT, allowed),
            DROPEFFECT_MOVE
        );
        drag.leave();
        assert_eq!(fs::read_to_string(file).unwrap(), "unchanged");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
    }
}
