//! Everything 1.4.1 and 1.5 both support the Unicode IPC v2 query.
use std::{
    cell::Cell,
    collections::HashMap,
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::Path,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::DataExchange::COPYDATASTRUCT,
        UI::{
            Shell::{DefSubclassProc, SetWindowSubclass},
            WindowsAndMessaging::{
                FindWindowW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_NOREMOVE,
                PeekMessageW, QS_SENDMESSAGE, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_COPYDATA,
            },
        },
    },
    core::w,
};

// Everything-SDK/ipc/everything_ipc.h: QUERY2W, LIST2 and ITEM2.
const QUERY2W: usize = 18;
const NAME_AND_SIZE: u32 = 0x01 | 0x10;
const MATCH_DIACRITICS: u32 = 0x10;
const TIMEOUT: Duration = Duration::from_millis(250);

pub(crate) fn folder_sizes(path: &Path, cancel: &AtomicBool) -> Option<HashMap<OsString, u64>> {
    let path = path.to_str()?;
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let search = format!("folder: parent:\"{path}\"\0");
    let window = super::MessageWindow::create().ok()?;
    let hwnd = window.0;
    let id = hwnd.0 as u32;
    // Reply HWND and ID, match flags, offset, all results, fields, sort by name.
    let header = [id, id, MATCH_DIACRITICS, 0, u32::MAX, NAME_AND_SIZE, 1];
    let mut bytes: Vec<u8> = header
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .chain(search.encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    let reply = exchange(hwnd, &mut bytes, cancel)?;
    decode(&reply)
}

// Everything allows one outstanding query per window. Replies run on the
// listing thread, so no window callback needs a pointer into its caller's stack.
thread_local! {
    static REPLY: Cell<Option<Vec<u8>>> = const { Cell::new(None) };
}

fn exchange(window: HWND, bytes: &mut [u8], cancel: &AtomicBool) -> Option<Vec<u8>> {
    let request = COPYDATASTRUCT {
        dwData: QUERY2W,
        cbData: bytes.len().try_into().ok()?,
        lpData: bytes.as_mut_ptr().cast(),
    };
    let start = Instant::now();
    let mut accepted = 0;
    // SAFETY: the calling thread owns the reply window. The synchronous send
    // borrows request and bytes only until it returns. No pointers are posted.
    unsafe {
        let server = FindWindowW(w!("EVERYTHING_TASKBAR_NOTIFICATION"), None)
            .or_else(|_| FindWindowW(w!("EVERYTHING_TASKBAR_NOTIFICATION_(1.5a)"), None))
            .ok()?;
        if !SetWindowSubclass(window, Some(receive), window.0 as u32 as usize, 0).as_bool() {
            return None;
        }
        REPLY.take();
        SendMessageTimeoutW(
            server,
            WM_COPYDATA,
            WPARAM(window.0 as usize),
            LPARAM(&raw const request as isize),
            SMTO_ABORTIFHUNG,
            TIMEOUT.as_millis() as u32,
            Some(&mut accepted),
        );
        while accepted != 0 && !cancel.load(Relaxed) {
            if let Some(bytes) = REPLY.take() {
                return Some(bytes);
            }
            let left = TIMEOUT.checked_sub(start.elapsed())?;
            MsgWaitForMultipleObjectsEx(
                None,
                left.as_millis() as u32,
                QS_SENDMESSAGE,
                MWMO_INPUTAVAILABLE,
            );
            // Dispatch sent messages without taking queued work from the caller.
            let _ = PeekMessageW(&mut MSG::default(), Some(window), 0, 0, PM_NOREMOVE);
        }
    }
    None
}

unsafe extern "system" fn receive(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: Windows provides COPYDATASTRUCT and its buffer for the duration
    // of WM_COPYDATA only. Copy the bytes before returning to the sender.
    unsafe {
        if message != WM_COPYDATA {
            return DefSubclassProc(window, message, w, l);
        }
        let Some(copy) = (l.0 as *const COPYDATASTRUCT).as_ref() else {
            return LRESULT(0);
        };
        if copy.dwData != id || copy.lpData.is_null() || copy.cbData as usize > isize::MAX as usize
        {
            return LRESULT(0);
        }
        let bytes = std::slice::from_raw_parts(copy.lpData.cast::<u8>(), copy.cbData as usize);
        REPLY.set(Some(bytes.to_vec()));
    }
    LRESULT(1)
}

fn decode(bytes: &[u8]) -> Option<HashMap<OsString, u64>> {
    let count = super::read_dword(bytes, 4)? as usize;
    if super::read_dword(bytes, 12)? != NAME_AND_SIZE {
        return None;
    }
    let items = bytes.get(20..)?.get(..count.checked_mul(8)?)?;
    let mut sizes = HashMap::with_capacity(count);
    for item in items.as_chunks::<8>().0 {
        let at = super::read_dword(item, 4)? as usize;
        let record = bytes.get(at..)?;
        let len = super::read_dword(record, 0)? as usize;
        let (name, rest) = record.get(4..)?.split_at_checked(len.checked_mul(2)?)?;
        // UTF-16 name, terminating NUL, then an unaligned signed size (-1 if unknown).
        let size = i64::from_le_bytes(*rest.strip_prefix(&[0, 0])?.first_chunk()?);
        if size >= 0 {
            let wide: Vec<_> = name
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .collect();
            sizes.insert(OsString::from_wide(&wide), size as u64);
        }
    }
    Some(sizes)
}
