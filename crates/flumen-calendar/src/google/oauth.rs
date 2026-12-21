//! Signing in to Google from a desktop app: the system browser opens
//! Google's page, which sends the browser back to a one-time listener on
//! `127.0.0.1` at a random port. PKCE (S256) ties the answer to this
//! request, and a random `state` refuses an answer from any other page.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use super::{Client, Endpoints, SCOPES};
use crate::net::{Http, Request, decode, encode};

/// Bytes from Windows' own random number generator.
pub fn random_bytes(n: usize) -> Vec<u8> {
    use windows::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    let mut bytes = vec![0u8; n];
    // SAFETY: the buffer is `n` bytes long, and no algorithm handle is
    // needed with the system's preferred generator.
    let status = unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    assert!(status.is_ok(), "the system random number generator failed");
    bytes
}

/// Base64 for URLs, with no padding.
pub fn base64url(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len() * 4 / 3 + 3);
    for chunk in bytes.chunks(3) {
        let n = match chunk.len() {
            3 => (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]),
            2 => (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8),
            _ => u32::from(chunk[0]) << 16,
        };
        let chars = chunk.len() + 1;
        for i in 0..chars {
            out.push(ABC[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// The S256 challenge for a PKCE verifier.
pub fn challenge(verifier: &str) -> String {
    base64url(&Sha256::digest(verifier.as_bytes()))
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SignInError {
    /// The person closed the page, refused, or took too long.
    Cancelled,
    /// A permission on Google's page was left unticked.
    NotAllowed,
    /// Google refused the request or the code.
    Refused(String),
    Network(String),
}

impl std::fmt::Display for SignInError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SignInError::Cancelled => f.write_str("The sign-in was cancelled."),
            SignInError::NotAllowed => f.write_str(
                "Flumen needs every permission on Google\u{2019}s page. Sign in again and tick each box.",
            ),
            SignInError::Refused(why) => write!(f, "Google refused the sign-in ({why})."),
            SignInError::Network(why) => write!(f, "Google can\u{2019}t be reached ({why})."),
        }
    }
}

/// Whether every permission a sign-in asks for is in `granted`, Google's
/// list of the ones given. Its page has a box for each, and one left
/// unticked still signs in. An answer without the list counts as all.
fn all_granted(granted: Option<&str>) -> bool {
    granted.is_none_or(|granted| {
        SCOPES
            .split_whitespace()
            .all(|asked| granted.split_whitespace().any(|given| given == asked))
    })
}

/// A sign-in waiting for the browser.
pub struct SignIn {
    pub url: String,
    listener: TcpListener,
    redirect: String,
    verifier: String,
    state: String,
}

impl SignIn {
    /// Starts listening and makes Google's page address.
    pub fn begin(endpoints: &Endpoints, client: &Client) -> std::io::Result<SignIn> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let redirect = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
        let verifier = base64url(&random_bytes(32));
        let state = base64url(&random_bytes(16));
        let url = format!(
            "{}?client_id={}&redirect_uri={}&response_type=code&scope={}&code_challenge={}\
             &code_challenge_method=S256&state={}&access_type=offline&prompt=consent",
            endpoints.auth,
            encode(&client.id),
            encode(&redirect),
            encode(SCOPES),
            challenge(&verifier),
            state
        );
        Ok(SignIn {
            url,
            listener,
            redirect,
            verifier,
            state,
        })
    }

    /// Waits for the browser's answer, up to `wait` or until `cancel`, and
    /// trades its code for the sign-in's refresh token.
    pub fn finish(
        self,
        http: &dyn Http,
        endpoints: &Endpoints,
        client: &Client,
        wait: Duration,
        cancel: &Arc<AtomicBool>,
    ) -> Result<String, SignInError> {
        let until = Instant::now() + wait;
        let code = loop {
            if cancel.load(Ordering::SeqCst) || Instant::now() > until {
                return Err(SignInError::Cancelled);
            }
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if let Some(answer) = answer(stream, &self.state, until) {
                        break answer?;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => return Err(SignInError::Network(e.to_string())),
            }
        };
        let request = Request::get(&endpoints.token).form(&[
            ("code", &code),
            ("client_id", &client.id),
            ("client_secret", &client.secret),
            ("redirect_uri", &self.redirect),
            ("grant_type", "authorization_code"),
            ("code_verifier", &self.verifier),
        ]);
        let response = http.send(&request).map_err(|e| SignInError::Network(e.0))?;
        let body = response.json().unwrap_or(serde_json::Value::Null);
        match body["refresh_token"].as_str() {
            Some(_) if response.status == 200 && !all_granted(body["scope"].as_str()) => {
                Err(SignInError::NotAllowed)
            }
            Some(token) if response.status == 200 => Ok(token.to_owned()),
            _ => Err(SignInError::Refused(
                body["error"]
                    .as_str()
                    .unwrap_or("no sign-in in the answer")
                    .to_owned(),
            )),
        }
    }
}

const PAGE: &str = "<!doctype html><meta charset=utf-8><title>Flumen</title>\
    <body style=\"font-family:Segoe UI,sans-serif;margin:48px\"><h2>{}</h2>\
    <p>You can close this tab and go back to Flumen.</p></body>";

/// Reads one request to the listener, giving up at `until`. `None` for one
/// that isn't this sign-in's answer, such as the browser asking for an
/// icon, or another program sending a `state` of its own, so the wait goes
/// on.
fn answer(
    mut stream: TcpStream,
    state: &str,
    until: Instant,
) -> Option<Result<String, SignInError>> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut buffer = vec![0u8; 8192];
    let mut read = 0;
    while read < buffer.len() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        let _ = stream.set_read_timeout(Some(left.min(Duration::from_secs(5))));
        match stream.read(&mut buffer[read..]) {
            Ok(0) => break,
            Ok(n) => {
                read += n;
                if buffer[..read].windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
    let target = request
        .lines()
        .next()?
        .split_whitespace()
        .nth(1)?
        .to_owned();
    let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
    let mut fields = std::collections::HashMap::new();
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            fields.insert(decode(k), decode(v));
        }
    }
    let respond = |stream: &mut TcpStream, heading: &str| {
        let page = PAGE.replace("{}", heading);
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
            page.len()
        );
    };
    if !fields.contains_key("code") && !fields.contains_key("error") {
        let _ = write!(
            stream,
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        return None;
    }
    if fields.get("state").map(String::as_str) != Some(state) {
        let page = PAGE.replace("{}", "This sign-in didn\u{2019}t come from Flumen.");
        let _ = write!(
            stream,
            "HTTP/1.1 400 Bad Request\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
            page.len()
        );
        return None;
    }
    if let Some(error) = fields.get("error") {
        respond(&mut stream, "Flumen wasn\u{2019}t signed in.");
        return Some(Err(if error == "access_denied" {
            SignInError::Cancelled
        } else {
            SignInError::Refused(error.clone())
        }));
    }
    if !all_granted(fields.get("scope").map(String::as_str)) {
        respond(&mut stream, "Flumen wasn\u{2019}t signed in.");
        return Some(Err(SignInError::NotAllowed));
    }
    respond(&mut stream, "Flumen is signed in to Google Calendar.");
    fields.get("code").cloned().map(Ok)
}

/// Opens `url` in the default browser.
pub fn open_browser(url: &str) -> Result<(), String> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::PCWSTR;
    if !(url.starts_with("https://") || url.starts_with("http://127.0.0.1")) {
        return Err("not a web address".into());
    }
    let verb: Vec<u16> = "open".encode_utf16().chain(Some(0)).collect();
    let file: Vec<u16> = url.encode_utf16().chain(Some(0)).collect();
    // SAFETY: both strings live across the call; no window owns it.
    let done = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if done.0 as isize > 32 {
        Ok(())
    } else {
        Err("Windows couldn\u{2019}t open the browser".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64url_and_the_pkce_challenge_match_rfc_7636() {
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(b"foo"), "Zm9v");
        // RFC 7636, appendix B.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let verifier = base64url(&random_bytes(32));
        assert_eq!(verifier.len(), 43);
        assert_ne!(verifier, base64url(&random_bytes(32)));
    }

    fn begin(endpoints: &Endpoints) -> (SignIn, Client, impl Fn(&str) -> String + Send + 'static) {
        let client = Client {
            id: "id".into(),
            secret: "s".into(),
        };
        let sign_in = SignIn::begin(endpoints, &client).unwrap();
        let port = sign_in.listener.local_addr().unwrap().port();
        let send = move |path: &str| {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            out
        };
        (sign_in, client, send)
    }

    #[test]
    fn a_wrong_state_is_refused_and_the_sign_in_still_waits_for_its_own() {
        let fake = super::super::fake::Fake::start();
        let endpoints = Endpoints::local(&fake.base());
        let (sign_in, client, send) = begin(&endpoints);
        assert!(sign_in.url.contains("code_challenge_method=S256"));
        assert!(sign_in.url.contains(&format!("state={}", sign_in.state)));
        let state = sign_in.state.clone();
        let other = std::thread::spawn(move || {
            let icon = send("/favicon.ico");
            let wrong = send("/?code=abc&state=wrong");
            let wrong_error = send("/?error=access_denied&state=wrong");
            let right = send(&format!("/?code=abc&state={state}"));
            (icon, wrong, wrong_error, right)
        });
        let cancel = Arc::new(AtomicBool::new(false));
        let http = crate::net::WinHttp::new(Duration::from_secs(2)).unwrap();
        let result = sign_in.finish(&http, &endpoints, &client, Duration::from_secs(20), &cancel);
        assert_eq!(result, Ok("fake-refresh".into()));
        let (icon, wrong, wrong_error, right) = other.join().unwrap();
        assert!(icon.starts_with("HTTP/1.1 404"));
        for refused in [wrong, wrong_error] {
            assert!(refused.starts_with("HTTP/1.1 400"), "{refused}");
            assert!(refused.contains("didn\u{2019}t come from Flumen"));
        }
        assert!(right.contains("Flumen is signed in"));
    }

    #[test]
    fn a_sign_in_asks_for_the_smallest_permissions() {
        let endpoints = Endpoints::local("http://127.0.0.1:9");
        let (sign_in, ..) = begin(&endpoints);
        let query = sign_in.url.split_once('?').unwrap().1;
        let scope = query
            .split('&')
            .find_map(|pair| pair.strip_prefix("scope="))
            .unwrap();
        assert_eq!(
            decode(scope).split(' ').collect::<Vec<_>>(),
            [
                "https://www.googleapis.com/auth/calendar.calendarlist.readonly",
                "https://www.googleapis.com/auth/calendar.events.readonly",
                "https://www.googleapis.com/auth/calendar.app.created",
            ]
        );
    }

    #[test]
    fn a_permission_left_unticked_is_not_a_sign_in() {
        let some = SCOPES.split_whitespace().next().unwrap();
        // Google names the permissions in the browser's answer, in the
        // token's, or in both.
        for (in_browser, in_token, signed_in) in [
            (None, None, true),
            (Some(SCOPES), Some(SCOPES), true),
            (Some(some), Some(some), false),
            (None, Some(some), false),
        ] {
            let fake = super::super::fake::Fake::start();
            fake.with(|s| s.granted = in_token.map(str::to_owned));
            let endpoints = Endpoints::local(&fake.base());
            let (sign_in, client, send) = begin(&endpoints);
            let mut path = format!("/?code=abc&state={}", sign_in.state);
            if let Some(scope) = in_browser {
                path.push_str(&format!("&scope={}", encode(scope)));
            }
            let browser = std::thread::spawn(move || send(&path));
            let cancel = Arc::new(AtomicBool::new(false));
            let http = crate::net::WinHttp::new(Duration::from_secs(2)).unwrap();
            let result =
                sign_in.finish(&http, &endpoints, &client, Duration::from_secs(20), &cancel);
            let page = browser.join().unwrap();
            if signed_in {
                assert_eq!(result, Ok("fake-refresh".into()));
                assert!(page.contains("Flumen is signed in"), "{page}");
            } else {
                assert_eq!(result, Err(SignInError::NotAllowed));
                if in_browser.is_some() {
                    assert!(page.contains("wasn\u{2019}t signed in"), "{page}");
                }
            }
        }
    }

    #[test]
    fn a_connection_that_sends_nothing_cant_hold_the_sign_in_past_its_wait() {
        let endpoints = Endpoints::local("http://127.0.0.1:9");
        let (sign_in, client, _) = begin(&endpoints);
        let port = sign_in.listener.local_addr().unwrap().port();
        let silent = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let http = crate::net::WinHttp::new(Duration::from_secs(2)).unwrap();
        let started = Instant::now();
        let result = sign_in.finish(&http, &endpoints, &client, Duration::from_secs(1), &cancel);
        assert_eq!(result, Err(SignInError::Cancelled));
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "{:?}",
            started.elapsed()
        );
        drop(silent);
    }
}
