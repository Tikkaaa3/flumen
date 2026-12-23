//! Every network call Flumen makes: HTTP and HTTPS through WinHTTP, which
//! takes Windows' proxy and certificate settings, with timeouts on every
//! step. It blocks, so only the calendar thread calls it.

pub use crate::platform::WinHttp;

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
#[cfg_attr(
    target_os = "macos",
    expect(dead_code, reason = "a Mac doesn't read responses yet")
)]
pub(crate) const MOST_BYTES: usize = 32 * 1024 * 1024;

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
