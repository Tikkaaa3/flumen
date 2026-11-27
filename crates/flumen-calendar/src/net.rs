//! Every network call Flumen makes: HTTP and HTTPS through WinHTTP, which
//! takes Windows' proxy and certificate settings, with timeouts on every
//! step. It blocks, so only the calendar thread calls it.

use std::time::Duration;

/// One request.
#[derive(Clone, Debug)]
pub struct Request {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

impl Request {
    pub fn get(url: impl Into<String>) -> Request {
        Request {
            method: "GET",
            url: url.into(),
            headers: vec![],
            body: None,
        }
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Request {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn json(mut self, method: &'static str, body: &serde_json::Value) -> Request {
        self.method = method;
        self.body = Some(body.to_string().into_bytes());
        self.header("Content-Type", "application/json; charset=utf-8")
    }

    pub fn form(mut self, fields: &[(&str, &str)]) -> Request {
        self.method = "POST";
        let body = fields
            .iter()
            .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
            .collect::<Vec<_>>()
            .join("&");
        self.body = Some(body.into_bytes());
        self.header("Content-Type", "application/x-www-form-urlencoded")
    }
}

#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    /// Header names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn json(&self) -> Option<serde_json::Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

/// Why a request got no response.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct NetError(pub String);

pub trait Http: Send + Sync {
    fn send(&self, request: &Request) -> Result<Response, NetError>;
}

/// Percent-encodes everything but the unreserved characters.
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Reads percent-encoding, with `+` as a space, as a form sends it.
pub fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' => {
                match text
                    .get(i + 1..i + 3)
                    .and_then(|hex| u8::from_str_radix(hex, 16).ok())
                {
                    Some(b) => {
                        out.push(b);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A URL split the way WinHTTP takes it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Url {
    pub secure: bool,
    pub host: String,
    pub port: u16,
    /// The path and query, starting with `/`.
    pub path: String,
}

impl Url {
    pub fn parse(text: &str) -> Option<Url> {
        let text = text.trim();
        let lower = text.to_ascii_lowercase();
        let (secure, rest) = if lower.starts_with("https://") {
            (true, &text[8..])
        } else if lower.starts_with("http://") {
            (false, &text[7..])
        } else {
            return None;
        };
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, path) = rest.split_at(end);
        let path = path.split('#').next().unwrap_or("");
        let authority = authority
            .rsplit_once('@')
            .map_or(authority, |(_, host)| host);
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) if !host.ends_with(']') || host.starts_with('[') => {
                (host, port.parse().ok()?)
            }
            _ => (authority, if secure { 443 } else { 80 }),
        };
        if host.is_empty() {
            return None;
        }
        let path = if path.is_empty() {
            "/".to_owned()
        } else if path.starts_with('?') {
            format!("/{path}")
        } else {
            path.to_owned()
        };
        Some(Url {
            secure,
            host: host.trim_matches(['[', ']']).to_owned(),
            port,
            path,
        })
    }

    /// Whether this is this computer itself, which a test or a check serves.
    pub fn is_loopback(&self) -> bool {
        matches!(self.host.as_str(), "127.0.0.1" | "localhost" | "::1")
    }
}

/// The most a response may hold: a feed or a page of events is far less.
const MOST_BYTES: usize = 32 * 1024 * 1024;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_split_into_host_port_and_path() {
        assert_eq!(
            Url::parse("https://www.googleapis.com/calendar/v3/x?y=1"),
            Some(Url {
                secure: true,
                host: "www.googleapis.com".into(),
                port: 443,
                path: "/calendar/v3/x?y=1".into()
            })
        );
        let local = Url::parse("http://127.0.0.1:5123?a").unwrap();
        assert_eq!(
            (local.port, local.path.as_str(), local.is_loopback()),
            (5123, "/?a", true)
        );
        assert_eq!(Url::parse("ftp://x"), None);
        assert_eq!(Url::parse("http://:80/"), None);
    }

    #[test]
    fn encoding_round_trips() {
        let text = "a b&c=d/é✓";
        assert_eq!(decode(&encode(text)), text);
        assert_eq!(decode("a+b%2Fc%zz"), "a b/c%zz");
    }
}
