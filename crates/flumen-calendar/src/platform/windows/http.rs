//! HTTP and HTTPS through WinHTTP.

use std::time::Duration;

use crate::net::{Http, MOST_BYTES, NetError, Request, Response, Url};

/// WinHTTP, with one session for every request.
pub struct WinHttp {
    session: Handle,
}

struct Handle(*mut core::ffi::c_void);

// SAFETY: a WinHTTP handle may be used from any thread, and WinHTTP
// serialises calls on one handle itself.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle came from WinHTTP and is closed once.
            unsafe {
                let _ = windows::Win32::Networking::WinHttp::WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

impl WinHttp {
    /// `timeout` bounds each of resolving, connecting, sending, and
    /// receiving.
    pub fn new(timeout: Duration) -> Result<WinHttp, NetError> {
        use windows::Win32::Networking::WinHttp::*;
        use windows::core::PCWSTR;
        let agent = wide("Flumen");
        // SAFETY: the strings live across the call; null proxy names ask
        // for Windows' own settings.
        let session = unsafe {
            WinHttpOpen(
                PCWSTR(agent.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        };
        if session.is_null() {
            return Err(NetError(last_error("WinHttpOpen")));
        }
        let session = Handle(session);
        let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
        // SAFETY: the session handle is open.
        unsafe { WinHttpSetTimeouts(session.0, ms, ms, ms, ms) }
            .map_err(|e| NetError(format!("WinHttpSetTimeouts: {e}")))?;
        Ok(WinHttp { session })
    }
}

fn last_error(what: &str) -> String {
    format!("{what}: {}", why(&windows::core::Error::from_thread()))
}

/// WinHTTP's errors in words: Windows has no text for them outside
/// winhttp.dll.
fn why(error: &windows::core::Error) -> String {
    match error.code().0 as u32 & 0xFFFF {
        12002 => "it took too long".into(),
        12007 => "the server's name wasn't found".into(),
        12029 => "the connection was refused".into(),
        12030 | 12031 => "the connection was dropped".into(),
        12175 => "its secure connection failed".into(),
        12152 => "it answered something that isn't HTTP".into(),
        code => match error.message() {
            m if !m.trim().is_empty() => m,
            _ => format!("error {code}"),
        },
    }
}

impl Http for WinHttp {
    fn send(&self, request: &Request) -> Result<Response, NetError> {
        use windows::Win32::Networking::WinHttp::*;
        use windows::core::PCWSTR;
        let url = Url::parse(&request.url)
            .ok_or_else(|| NetError(format!("not a link: {}", request.url)))?;
        let host = wide(&url.host);
        // SAFETY: every pointer passed lives across its call, every handle
        // is checked before use, and each is closed by `Handle`.
        unsafe {
            let connect = Handle(WinHttpConnect(
                self.session.0,
                PCWSTR(host.as_ptr()),
                url.port,
                0,
            ));
            if connect.0.is_null() {
                return Err(NetError(last_error("connect")));
            }
            let verb = wide(request.method);
            let path = wide(&url.path);
            let flags = if url.secure {
                WINHTTP_FLAG_SECURE
            } else {
                WINHTTP_OPEN_REQUEST_FLAGS(0)
            };
            let handle = Handle(WinHttpOpenRequest(
                connect.0,
                PCWSTR(verb.as_ptr()),
                PCWSTR(path.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                flags,
            ));
            if handle.0.is_null() {
                return Err(NetError(last_error("open request")));
            }
            // A redirect never goes from HTTPS to HTTP.
            let policy = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP.to_ne_bytes();
            let _ = WinHttpSetOption(
                Some(handle.0),
                WINHTTP_OPTION_REDIRECT_POLICY,
                Some(&policy),
            );
            let mut headers = String::new();
            for (name, value) in &request.headers {
                headers.push_str(&format!("{name}: {value}\r\n"));
            }
            let headers: Vec<u16> = headers.encode_utf16().collect();
            let body = request.body.as_deref().unwrap_or(&[]);
            WinHttpSendRequest(
                handle.0,
                (!headers.is_empty()).then_some(&headers[..]),
                (!body.is_empty()).then_some(body.as_ptr().cast()),
                body.len() as u32,
                body.len() as u32,
                0,
            )
            .map_err(|e| NetError(why(&e)))?;
            WinHttpReceiveResponse(handle.0, std::ptr::null_mut())
                .map_err(|e| NetError(why(&e)))?;
            let mut status: u32 = 0;
            let mut size = 4u32;
            WinHttpQueryHeaders(
                handle.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some((&mut status as *mut u32).cast()),
                &mut size,
                std::ptr::null_mut(),
            )
            .map_err(|e| NetError(why(&e)))?;
            let mut length = 0u32;
            let _ = WinHttpQueryHeaders(
                handle.0,
                WINHTTP_QUERY_RAW_HEADERS_CRLF,
                PCWSTR::null(),
                None,
                &mut length,
                std::ptr::null_mut(),
            );
            let mut raw = vec![0u16; (length as usize / 2) + 1];
            let mut headers = vec![];
            if WinHttpQueryHeaders(
                handle.0,
                WINHTTP_QUERY_RAW_HEADERS_CRLF,
                PCWSTR::null(),
                Some(raw.as_mut_ptr().cast()),
                &mut length,
                std::ptr::null_mut(),
            )
            .is_ok()
            {
                let text = String::from_utf16_lossy(&raw[..length as usize / 2]);
                for line in text.split("\r\n").skip(1) {
                    if let Some((name, value)) = line.split_once(':') {
                        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
                    }
                }
            }
            let mut body = vec![];
            loop {
                let mut available = 0u32;
                WinHttpQueryDataAvailable(handle.0, &mut available)
                    .map_err(|e| NetError(why(&e)))?;
                if available == 0 {
                    break;
                }
                if body.len() + available as usize > MOST_BYTES {
                    return Err(NetError("the response is too large".into()));
                }
                let at = body.len();
                body.resize(at + available as usize, 0);
                let mut read = 0u32;
                WinHttpReadData(
                    handle.0,
                    body[at..].as_mut_ptr().cast(),
                    available,
                    &mut read,
                )
                .map_err(|e| NetError(why(&e)))?;
                body.truncate(at + read as usize);
                if read == 0 {
                    break;
                }
            }
            Ok(Response {
                status: status as u16,
                headers,
                body,
            })
        }
    }
}
