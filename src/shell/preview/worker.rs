//! The process that asks Windows for preview handlers. It treats a handler as
//! File Explorer does, in the same order and with the same values, and does
//! nothing else. It ends when the window that started it closes the pipe.
use super::{
    keys::worth_asking,
    protocol::{Command, Event, Failure},
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    fs::File,
    io,
    os::windows::io::{FromRawHandle, RawHandle},
    path::Path,
    rc::Rc,
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{COLORREF, E_NOINTERFACE, HWND, LPARAM, LRESULT, RECT, S_FALSE, WPARAM},
        Graphics::Gdi::{COLOR_WINDOW, GetSysColorBrush},
        Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType},
        System::{
            Com::{
                CLSCTX_LOCAL_SERVER, CoCreateInstance, IServiceProvider, IServiceProvider_Impl,
                IStream, STGM_READ,
            },
            Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode},
            LibraryLoader::GetModuleHandleW,
            Ole::IObjectWithSite,
        },
        UI::{
            Input::KeyboardAndMouse::SetFocus,
            Shell::{
                BHID_Stream, IInitializeWithItem, IPreviewHandler, IPreviewHandlerFrame,
                IPreviewHandlerFrame_Impl, IPreviewHandlerVisuals, IShellItem,
                PREVIEWHANDLERFRAMEINFO,
                PropertiesSystem::{IInitializeWithFile, IInitializeWithStream},
                SHCreateItemFromParsingName, SHCreateMemStream,
            },
            WindowsAndMessaging::{
                ACCEL, CreateAcceleratorTableW, CreateWindowExW, DefWindowProcW, DispatchMessageW,
                FALT, FCONTROL, FSHIFT, FVIRTKEY, GetClientRect, GetMessageW, HWND_MESSAGE, MSG,
                NONCLIENTMETRICSW, PostMessageW, PostQuitMessage, RegisterClassW,
                SPI_GETNONCLIENTMETRICS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetWindowPos,
                SystemParametersInfoW, TranslateMessage, WM_APP, WM_DESTROY, WNDCLASSW, WS_CHILD,
                WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
            },
        },
    },
    core::{Error, GUID, Interface, PCWSTR, Result, implement, w},
};

pub(crate) const WORKER: &str = "--preview-host";

/// Reads the two pipe handles that follow the switch.
pub(crate) fn pipes(input: Option<&str>, output: Option<&str>) -> Option<(usize, usize)> {
    let handle = |text: Option<&str>| text?.parse().ok().filter(|&handle| handle != 0);
    Some((handle(input)?, handle(output)?))
}

/// The way to the window, and its answers about keys.
struct Line {
    out: RefCell<File>,
    answers: Receiver<(u32, bool)>,
    asked: Cell<u32>,
}

type Reply = Rc<Line>;

/// How long the window may take to say whether a key is for it.
const ANSWER: Duration = Duration::from_millis(100);

fn reply(line: &Line, event: Event) {
    // The window has gone if this fails. Reading then ends the process.
    let _ = event.write(&mut *line.out.borrow_mut());
}

/// Offers the window a key. Only the window can say whether it wants it.
fn pass_on(line: &Line, message: &MSG) -> bool {
    if !worth_asking(message.message, message.wParam.0) {
        return false;
    }
    let number = line.asked.get().wrapping_add(1);
    line.asked.set(number);
    reply(
        line,
        Event::Key {
            number,
            message: message.message,
            wparam: message.wParam.0,
            lparam: message.lParam.0,
        },
    );
    let deadline = Instant::now() + ANSWER;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match line.answers.recv_timeout(left) {
            Ok((answered, taken)) if answered == number => return taken,
            // This one came too late for the key before.
            Ok(_) => {}
            Err(_) => return false,
        }
    }
}

pub(crate) fn run((input, output): (usize, usize)) -> io::Result<()> {
    let pipe = |handle: usize| {
        let raw = windows::Win32::Foundation::HANDLE(handle as _);
        // Only the process that made these pipes can have passed them on.
        (unsafe { GetFileType(raw) } == FILE_TYPE_PIPE)
            .then(|| unsafe { File::from_raw_handle(handle as RawHandle) })
    };
    let (Some(mut input), Some(output)) = (pipe(input), pipe(output)) else {
        return Ok(());
    };
    // A handler that crashes ends quietly. Nobody is looking for its dialog.
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };
    let _apartment = crate::shell::Apartment::ole().map_err(io::Error::other)?;
    let window = window().map_err(io::Error::other)?;
    let (answer, answers) = channel();
    let out = Rc::new(Line {
        out: RefCell::new(output),
        answers,
        asked: Cell::new(0),
    });
    reply(&out, Event::Window(window.0 as isize));

    // A handler may pump messages while it works. Commands wait in a queue of
    // ours until it has finished, and only then is the newest one looked at.
    let (send, commands) = channel();
    let wake = window.0 as isize;
    std::thread::spawn(move || {
        while let Ok(command) = Command::read(&mut input) {
            if let Command::Taken(number, taken) = command {
                let _ = answer.send((number, taken));
                continue;
            }
            if send.send(command).is_err() {
                return;
            }
            let _ = unsafe { PostMessageW(Some(HWND(wake as _)), WAKE, WPARAM(0), LPARAM(0)) };
        }
        drop(send);
        let _ = unsafe { PostMessageW(Some(HWND(wake as _)), CLOSED, WPARAM(0), LPARAM(0)) };
    });

    let mut host = Host {
        window,
        out,
        handlers: HashMap::new(),
        current: None,
    };
    let mut message = MSG::default();
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        // Keys only come here from a handler that didn't take the keyboard.
        if !pass_on(&host.out, &message) {
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        host.follow(&commands);
    }
    host.unload();
    host.handlers.clear();
    Ok(())
}

const WAKE: u32 = WM_APP + 1;
const CLOSED: u32 = WM_APP + 2;

fn window() -> Result<HWND> {
    let instance = unsafe { GetModuleHandleW(None) }?;
    let class = WNDCLASSW {
        lpfnWndProc: Some(procedure),
        hInstance: instance.into(),
        lpszClassName: w!("RSExplorerPreviewer"),
        // Some handlers leave a margin. File Explorer's is white, in dark mode too.
        hbrBackground: unsafe { GetSysColorBrush(COLOR_WINDOW) },
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&class);
        // The pane's window takes it over. Until then it belongs to nobody.
        CreateWindowExW(
            Default::default(),
            class.lpszClassName,
            None,
            WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance.into()),
            None,
        )
    }
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        // The pane's window went away and took this one along.
        CLOSED | WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

struct Host {
    window: HWND,
    out: Reply,
    /// A handler is kept for the next file of its type.
    handlers: HashMap<u128, IPreviewHandler>,
    current: Option<(u32, IPreviewHandler)>,
}

impl Host {
    /// Only the newest file is worth opening. The user has passed the others.
    fn follow(&mut self, commands: &Receiver<Command>) {
        while let Some(command) = newest(commands) {
            match command {
                Command::Show {
                    ticket,
                    class,
                    size,
                    path,
                    contents,
                } => {
                    self.unload();
                    self.resize(size.0, size.1);
                    let event = match self.show(ticket, &class, &path, contents.as_deref()) {
                        Ok(event) => event,
                        Err(failure) => {
                            // It never got as far as opening the file.
                            reply(&self.out, Event::Unloaded(ticket));
                            Event::Failed(ticket, failure)
                        }
                    };
                    reply(&self.out, event);
                }
                Command::Resize(width, height) => self.resize(width, height),
                Command::Focus => {
                    if let Some((_, handler)) = &self.current {
                        unsafe {
                            let _ = SetFocus(Some(self.window));
                            let _ = handler.SetFocus();
                        }
                    }
                }
                Command::Unload(ticket) => {
                    // A file passed over in the queue counts as put away too.
                    if self.current.as_ref().is_none_or(|(t, _)| *t <= ticket) {
                        self.unload();
                        reply(&self.out, Event::Unloaded(ticket));
                    }
                }
                // The thread that reads has dealt with it.
                Command::Taken(..) => {}
            }
        }
    }

    fn area(&self) -> RECT {
        let mut area = RECT::default();
        let _ = unsafe { GetClientRect(self.window, &mut area) };
        area
    }

    fn resize(&mut self, width: i32, height: i32) {
        let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER;
        let _ = unsafe { SetWindowPos(self.window, None, 0, 0, width, height, flags) };
        if let Some((_, handler)) = &self.current {
            let _ = unsafe { handler.SetRect(&self.area()) };
        }
    }

    fn unload(&mut self) {
        let Some((ticket, handler)) = self.current.take() else {
            return;
        };
        unsafe {
            let _ = handler.Unload();
            if let Ok(object) = handler.cast::<IObjectWithSite>() {
                let _ = object.SetSite(None::<&windows::core::IUnknown>);
            }
        }
        reply(&self.out, Event::Unloaded(ticket));
    }

    fn show(
        &mut self,
        ticket: u32,
        class: &GUID,
        path: &Path,
        contents: Option<&[u8]>,
    ) -> std::result::Result<Event, Failure> {
        // A handler that failed is not asked again: its entry is only put back
        // once it has taken a file.
        let handler = match self.handlers.remove(&class.to_u128()) {
            Some(handler) => handler,
            None => start(class)?,
        };
        initialize(&handler, path, contents)?;
        self.handlers.insert(class.to_u128(), handler.clone());
        self.current = Some((ticket, handler.clone()));
        let drawn = unsafe {
            if let Ok(object) = handler.cast::<IObjectWithSite>() {
                let frame: IPreviewHandlerFrame = Frame {
                    out: self.out.clone(),
                }
                .into();
                let _ = object.SetSite(&frame);
            }
            let area = self.area();
            handler
                .SetWindow(self.window, &area)
                .and_then(|()| {
                    dress(&handler);
                    handler.DoPreview()
                })
                .and_then(|()| handler.SetRect(&self.area()).or(Ok(())))
        };
        // File Explorer says nothing about a handler that opened the file and
        // could not draw it.
        Ok(match drawn {
            Ok(()) => Event::Shown(ticket),
            Err(_) => Event::Blank(ticket),
        })
    }
}

/// The last file asked for, with everything before it dropped. Other commands
/// keep their order.
fn newest(commands: &Receiver<Command>) -> Option<Command> {
    let mut found = commands.try_recv().ok()?;
    while matches!(found, Command::Show { .. }) {
        match commands.try_recv() {
            Ok(next @ (Command::Show { .. } | Command::Unload(_))) => found = next,
            Ok(Command::Resize(width, height)) => {
                if let Command::Show { size, .. } = &mut found {
                    *size = (width, height);
                }
            }
            Ok(Command::Focus | Command::Taken(..)) => {}
            Err(_) => break,
        }
    }
    Some(found)
}

/// The handler gets a process of its own from Windows, usually prevhost, with
/// the rights this one has. File Explorer lowers only its request, which some
/// versions of Windows refuse. A request from a process that is low itself is
/// always taken.
fn start(class: &GUID) -> std::result::Result<IPreviewHandler, Failure> {
    unsafe { CoCreateInstance(class, None, CLSCTX_LOCAL_SERVER) }.map_err(|_| Failure::Plain)
}

/// A stream, else the Shell's item, else the file's name.
fn initialize(
    handler: &IPreviewHandler,
    path: &Path,
    contents: Option<&[u8]>,
) -> std::result::Result<(), Failure> {
    let wide = crate::shell::shell_path(path).map_err(|_| Failure::Plain)?;
    let item: Result<IShellItem> =
        unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) };
    let given = |result: Result<()>| result.is_ok();
    let stream = || -> Option<IStream> {
        match (contents, &item) {
            // Unpacking takes more rights than this process has.
            (Some(contents), _) => unsafe { SHCreateMemStream(Some(contents)) },
            (None, Ok(item)) => unsafe { item.BindToHandler(None, &BHID_Stream) }.ok(),
            (None, Err(_)) => None,
        }
    };
    if let Ok(target) = handler.cast::<IInitializeWithStream>()
        && let Some(stream) = stream()
        && given(unsafe { target.Initialize(&stream, STGM_READ.0) })
    {
        return Ok(());
    }
    if let (Ok(target), Ok(item)) = (handler.cast::<IInitializeWithItem>(), &item)
        && given(unsafe { target.Initialize(item, STGM_READ.0) })
    {
        return Ok(());
    }
    match handler.cast::<IInitializeWithFile>() {
        Ok(target) if path.is_file() => {
            unsafe { target.Initialize(PCWSTR(wide.as_ptr()), STGM_READ.0) }
                .map_err(|_| Failure::Named)
        }
        // There is no file to name inside a compressed folder.
        Ok(_) => Err(Failure::Named),
        Err(_) => Err(Failure::Plain),
    }
}

/// File Explorer passes white, black and the message font, in dark mode too.
fn dress(handler: &IPreviewHandler) {
    let Ok(visuals) = handler.cast::<IPreviewHandlerVisuals>() else {
        return;
    };
    let mut metrics = NONCLIENTMETRICSW {
        cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    unsafe {
        let _ = visuals.SetBackgroundColor(COLORREF(0xFFFFFF));
        let _ = visuals.SetTextColor(COLORREF(0));
        if SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            metrics.cbSize,
            Some((&raw mut metrics).cast()),
            Default::default(),
        )
        .is_ok()
        {
            let _ = visuals.SetFont(&metrics.lfMessageFont);
        }
    }
}

/// What a handler may ask of the window it is shown in.
#[implement(IPreviewHandlerFrame, IServiceProvider)]
struct Frame {
    out: Reply,
}

impl IPreviewHandlerFrame_Impl for Frame_Impl {
    /// The keys worth offering: every letter with Alt or Ctrl, the function
    /// keys, and Tab both ways.
    fn GetWindowContext(&self) -> Result<PREVIEWHANDLERFRAMEINFO> {
        let mut keys = Vec::with_capacity(66);
        let mut add = |flags, key: u8| {
            keys.push(ACCEL {
                fVirt: FVIRTKEY | flags,
                key: u16::from(key),
                cmd: 0,
            });
        };
        for flags in [FALT, FCONTROL] {
            (b'A'..=b'Z').for_each(|key| add(flags, key));
        }
        (0x70..=0x7B).for_each(|key| add(Default::default(), key));
        add(Default::default(), 9);
        add(FSHIFT, 9);
        Ok(PREVIEWHANDLERFRAMEINFO {
            haccel: unsafe { CreateAcceleratorTableW(&keys) }?,
            cAccelEntries: keys.len() as u32,
        })
    }

    fn TranslateAccelerator(&self, message: *const MSG) -> Result<()> {
        match unsafe { message.as_ref() } {
            Some(message) if pass_on(&self.out, message) => Ok(()),
            _ => Err(Error::from_hresult(S_FALSE)),
        }
    }
}

impl IServiceProvider_Impl for Frame_Impl {
    fn QueryService(
        &self,
        _: *const GUID,
        _: *const GUID,
        object: *mut *mut core::ffi::c_void,
    ) -> Result<()> {
        if !object.is_null() {
            unsafe { object.write(std::ptr::null_mut()) };
        }
        Err(E_NOINTERFACE.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(ticket: u32) -> Command {
        Command::Show {
            ticket,
            class: GUID::zeroed(),
            size: (1, 1),
            path: "a".into(),
            contents: None,
        }
    }

    #[test]
    fn only_the_newest_file_is_opened_at_the_newest_size() {
        let (send, commands) = channel();
        for command in [file(1), Command::Resize(5, 6), file(2), file(3)] {
            send.send(command).unwrap();
        }
        assert_eq!(newest(&commands), Some(file(3)));
        assert_eq!(newest(&commands), None);
        for command in [file(4), Command::Resize(7, 8), Command::Focus] {
            send.send(command).unwrap();
        }
        assert!(matches!(
            newest(&commands),
            Some(Command::Show {
                ticket: 4,
                size: (7, 8),
                ..
            })
        ));
        for command in [file(5), Command::Unload(5), Command::Resize(1, 2)] {
            send.send(command).unwrap();
        }
        assert_eq!(newest(&commands), Some(Command::Unload(5)));
        assert_eq!(newest(&commands), Some(Command::Resize(1, 2)));
    }

    #[test]
    fn pipes_are_two_real_handles() {
        assert_eq!(pipes(Some("12"), Some("340")), Some((12, 340)));
        assert_eq!(pipes(Some("0"), Some("340")), None);
        assert_eq!(pipes(Some("x"), Some("340")), None);
        assert_eq!(pipes(Some("12"), None), None);
    }
}
