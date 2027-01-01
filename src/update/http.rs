//! One GET over WinHTTP, through the proxy that Windows is set to use.
use crate::shell::windows_error;
use std::{ffi::c_void, io};
use windows::{
    Win32::{
        Foundation::{ERROR_BAD_NET_RESP, ERROR_FILE_TOO_LARGE, ERROR_NETWORK_UNREACHABLE},
        Networking::WinHttp::{
            URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
            WINHTTP_INTERNET_SCHEME_HTTPS, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_FLAG_NUMBER,
            WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl,
            WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData,
            WinHttpReceiveResponse, WinHttpSendRequest,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> io::Result<Self> {
        if raw.is_null() {
            Err(unreachable(windows::core::Error::from_thread()))
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Windows has no words of its own for most of what WinHTTP reports.
fn unreachable(error: windows::core::Error) -> io::Error {
    let detail = format!("The server could not be reached: {error:?}");
    io::Error::new(
        io::ErrorKind::NetworkUnreachable,
        windows_error(ERROR_NETWORK_UNREACHABLE, &detail),
    )
}

/// Hands what is at `url` to `each`, piece by piece. Redirections are followed, never from HTTPS to HTTP.
pub(super) fn get(
    url: &str,
    limit: u64,
    mut each: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let wide: Vec<u16> = url.encode_utf16().chain([0]).collect();
    let mut parts = URL_COMPONENTS {
        dwStructSize: size_of::<URL_COMPONENTS>() as u32,
        dwHostNameLength: u32::MAX,
        dwUrlPathLength: u32::MAX,
        ..Default::default()
    };
    unsafe { WinHttpCrackUrl(&wide[..wide.len() - 1], 0, &mut parts) }?;
    // Both point into `wide`. The path goes to its end, and the host has no end of its own.
    let host = unsafe {
        std::slice::from_raw_parts(parts.lpszHostName.0, parts.dwHostNameLength as usize)
    };
    let host = HSTRING::from_wide(host);
    let flags = if parts.nScheme == WINHTTP_INTERNET_SCHEME_HTTPS {
        WINHTTP_FLAG_SECURE
    } else {
        WINHTTP_OPEN_REQUEST_FLAGS(0)
    };
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("RSExplorer"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        let server = Handle::new(WinHttpConnect(session.0, &host, parts.nPort, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            server.0,
            w!("GET"),
            PCWSTR(parts.lpszUrlPath.0),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        ))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).map_err(unreachable)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(unreachable)?;
        let mut status = 0u32;
        let mut size = size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut size,
            std::ptr::null_mut(),
        )?;
        if status != 200 {
            let detail = format!("{url} answered {status}");
            return Err(io::Error::other(windows_error(ERROR_BAD_NET_RESP, &detail)));
        }
        let mut buffer = vec![0u8; 64 << 10];
        let mut total = 0;
        loop {
            let mut read = 0;
            WinHttpReadData(
                request.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut read,
            )
            .map_err(unreachable)?;
            if read == 0 {
                return Ok(());
            }
            total += u64::from(read);
            if total > limit {
                let detail = format!("{url} is larger than {limit} bytes");
                return Err(io::Error::other(windows_error(
                    ERROR_FILE_TOO_LARGE,
                    &detail,
                )));
            }
            each(&buffer[..read as usize])?;
        }
    }
}
