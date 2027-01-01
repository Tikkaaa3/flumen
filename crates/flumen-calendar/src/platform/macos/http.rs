//! HTTP and HTTPS through `NSURLSession`, which takes the Mac's proxy and
//! certificate settings.

use std::ptr::null_mut;
use std::sync::Mutex;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use block2::DynBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{
    NSData, NSError, NSHTTPURLResponse, NSMutableURLRequest, NSObject, NSObjectProtocol, NSString,
    NSURL, NSURLAuthenticationChallenge, NSURLAuthenticationMethodServerTrust, NSURLCredential,
    NSURLErrorDomain, NSURLRequest, NSURLRequestCachePolicy, NSURLSession,
    NSURLSessionAuthChallengeDisposition, NSURLSessionConfiguration, NSURLSessionDataDelegate,
    NSURLSessionDataTask, NSURLSessionDelegate, NSURLSessionTask, NSURLSessionTaskDelegate,
};

use crate::net::{Http, MOST_BYTES, NetError, Request, Response, Url};

/// The longest a whole request may take. `timeout` only bounds each wait for
/// the next piece, so a server that sends a byte now and then would
/// otherwise hold the calendar thread for as long as it likes.
const WHOLE: Duration = Duration::from_secs(300);

/// `tls_protocol_version_TLSv12`, the oldest one a connection may use.
const TLS_1_2: u16 = 0x0303;

/// One session for every request. The name is the one the shared code uses
/// for the way to the internet.
pub struct WinHttp {
    session: Retained<NSURLSession>,
}

impl WinHttp {
    /// `timeout` bounds each wait: for the connection, and for the next piece
    /// of the answer.
    pub fn new(timeout: Duration) -> Result<WinHttp, NetError> {
        Ok(WinHttp::within(timeout, WHOLE.max(timeout)))
    }

    /// `whole` is the longest a request may take in all.
    fn within(timeout: Duration, whole: Duration) -> WinHttp {
        autoreleasepool(|_| {
            // Nothing of a request stays on the Mac. With a cache a server's
            // 304 would come back as the kept answer.
            let config = NSURLSessionConfiguration::ephemeralSessionConfiguration();
            config.setRequestCachePolicy(NSURLRequestCachePolicy::ReloadIgnoringLocalCacheData);
            config.setURLCache(None);
            config.setHTTPCookieStorage(None);
            config.setHTTPShouldSetCookies(false);
            config.setURLCredentialStorage(None);
            config.setTimeoutIntervalForRequest(timeout.as_secs_f64());
            config.setTimeoutIntervalForResource(whole.as_secs_f64());
            // SAFETY: the property is a `tls_protocol_version_t`, a `uint16_t`.
            let () = unsafe { msg_send![&*config, setTLSMinimumSupportedProtocolVersion: TLS_1_2] };
            WinHttp {
                session: NSURLSession::sessionWithConfiguration(&config),
            }
        })
    }
}

impl Drop for WinHttp {
    fn drop(&mut self) {
        self.session.invalidateAndCancel();
    }
}

impl Http for WinHttp {
    fn send(&self, request: &Request) -> Result<Response, NetError> {
        let not_a_link = || NetError(format!("not a link: {}", request.url));
        let url = Url::parse(&request.url).ok_or_else(not_a_link)?;
        autoreleasepool(|_| {
            let url =
                NSURL::URLWithString(&NSString::from_str(&address(&url))).ok_or_else(not_a_link)?;
            let asked = NSMutableURLRequest::requestWithURL(&url);
            asked.setHTTPMethod(&NSString::from_str(request.method));
            let own = [("User-Agent".to_owned(), "Flumen".to_owned())];
            for (name, value) in own.iter().chain(&request.headers) {
                asked.setValue_forHTTPHeaderField(
                    Some(&NSString::from_str(value)),
                    &NSString::from_str(name),
                );
            }
            if let Some(body) = &request.body {
                asked.setHTTPBody(Some(&NSData::with_bytes(body)));
            }
            let (tell, told) = channel();
            let answer = Answer::new(tell);
            let task = self.session.dataTaskWithRequest(&asked);
            task.setDelegate(Some(ProtocolObject::from_ref(&*answer)));
            task.resume();
            // Every task ends, at the latest after `WHOLE`.
            told.recv()
                .unwrap_or_else(|_| Err(NetError("it gave no answer".into())))
        })
    }
}

/// The link as `NSURL` takes it, from the parts Windows' way uses too: no
/// name and password in it, and a letter no link may hold is encoded.
fn address(url: &Url) -> String {
    let scheme = if url.secure { "https" } else { "http" };
    let host = match url.host.contains(':') {
        true => format!("[{}]", url.host),
        false => url.host.clone(),
    };
    let port = match (url.secure, url.port) {
        (true, 443) | (false, 80) => String::new(),
        (_, port) => format!(":{port}"),
    };
    let mut path = String::with_capacity(url.path.len());
    for byte in url.path.bytes() {
        match byte {
            b'!' | b'$'..=b';' | b'=' | b'?'..=b'Z' | b'_' | b'a'..=b'z' | b'~' => {
                path.push(byte.into());
            }
            _ => path.push_str(&format!("%{byte:02X}")),
        }
    }
    format!("{scheme}://{host}{port}{path}")
}

/// What came of one request so far.
struct Heard {
    /// None once there was too much of it.
    body: Mutex<Option<Vec<u8>>>,
    tell: Sender<Result<Response, NetError>>,
}

define_class!(
    /// What macOS calls about one request, in turn, on a thread of its own.
    // SAFETY: `NSObject` asks nothing of a subclass, and this one has no
    // `Drop`.
    #[unsafe(super(NSObject))]
    #[ivars = Heard]
    struct Answer;

    unsafe impl NSObjectProtocol for Answer {}

    unsafe impl NSURLSessionDelegate for Answer {}

    unsafe impl NSURLSessionTaskDelegate for Answer {
        /// A redirect never goes from HTTPS to HTTP. One that isn't followed
        /// is the answer itself.
        #[unsafe(method(URLSession:task:willPerformHTTPRedirection:newRequest:completionHandler:))]
        fn redirects(
            &self,
            _: &NSURLSession,
            _: &NSURLSessionTask,
            response: &NSHTTPURLResponse,
            request: &NSURLRequest,
            follow: &DynBlock<dyn Fn(*mut NSURLRequest)>,
        ) {
            let to = match may_follow(response.URL(), request.URL()) {
                true => std::ptr::from_ref(request).cast_mut(),
                false => null_mut(),
            };
            follow.call((to,));
        }

        /// A server, a proxy, or a site that asks who the person is gets no
        /// answer, so macOS never looks for one in the Keychain. The site's
        /// own certificate is checked as always.
        #[unsafe(method(URLSession:task:didReceiveChallenge:completionHandler:))]
        fn is_asked(
            &self,
            _: &NSURLSession,
            _: &NSURLSessionTask,
            question: &NSURLAuthenticationChallenge,
            answer: &DynBlock<dyn Fn(NSURLSessionAuthChallengeDisposition, *mut NSURLCredential)>,
        ) {
            let method = question.protectionSpace().authenticationMethod();
            // SAFETY: a constant of the system's.
            let certificate = *method == *unsafe { NSURLAuthenticationMethodServerTrust };
            let how = match certificate {
                true => NSURLSessionAuthChallengeDisposition::PerformDefaultHandling,
                false => NSURLSessionAuthChallengeDisposition::RejectProtectionSpace,
            };
            answer.call((how, null_mut()));
        }

        #[unsafe(method(URLSession:task:didCompleteWithError:))]
        fn ends(&self, _: &NSURLSession, task: &NSURLSessionTask, error: Option<&NSError>) {
            let _ = self.ivars().tell.send(self.result(task, error));
        }
    }

    unsafe impl NSURLSessionDataDelegate for Answer {
        #[unsafe(method(URLSession:dataTask:didReceiveData:))]
        fn receives(&self, _: &NSURLSession, task: &NSURLSessionDataTask, data: &NSData) {
            let mut body = self.ivars().body.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(kept) = body.as_mut() {
                if kept.len() + data.len() <= MOST_BYTES {
                    kept.extend_from_slice(&data.to_vec());
                } else {
                    *body = None;
                    task.cancel();
                }
            }
        }
    }
);

impl Answer {
    fn new(tell: Sender<Result<Response, NetError>>) -> Retained<Answer> {
        let this = Answer::alloc().set_ivars(Heard {
            body: Mutex::new(Some(vec![])),
            tell,
        });
        // SAFETY: `init` is `NSObject`'s own.
        unsafe { msg_send![super(this), init] }
    }

    fn result(
        &self,
        task: &NSURLSessionTask,
        error: Option<&NSError>,
    ) -> Result<Response, NetError> {
        let mut body = self.ivars().body.lock().unwrap_or_else(|e| e.into_inner());
        let Some(body) = body.as_mut() else {
            return Err(NetError("the response is too large".into()));
        };
        if let Some(error) = error {
            return Err(NetError(why(error)));
        }
        let response = task
            .response()
            .and_then(|r| r.downcast::<NSHTTPURLResponse>().ok())
            .ok_or_else(|| NetError(NOT_HTTP.into()))?;
        let mut headers = vec![];
        let (names, values) = response.allHeaderFields().to_vecs();
        for (name, value) in names.into_iter().zip(values) {
            if let (Ok(name), Ok(value)) =
                (name.downcast::<NSString>(), value.downcast::<NSString>())
            {
                headers.push((name.to_string().to_ascii_lowercase(), value.to_string()));
            }
        }
        Ok(Response {
            status: u16::try_from(response.statusCode()).unwrap_or(0),
            headers,
            body: std::mem::take(body),
        })
    }
}

fn may_follow(from: Option<Retained<NSURL>>, to: Option<Retained<NSURL>>) -> bool {
    let secure = |url: Option<Retained<NSURL>>| {
        url.and_then(|url| url.scheme())
            .is_some_and(|scheme| scheme.to_string().eq_ignore_ascii_case("https"))
    };
    secure(to) || !secure(from)
}

const NOT_HTTP: &str = "it answered something that isn't HTTP";

/// An error in the words Windows' way has for it, or in macOS's own.
fn why(error: &NSError) -> String {
    // SAFETY: a constant of the system's.
    let of_a_url = *error.domain() == *unsafe { NSURLErrorDomain };
    match words(error.code()).filter(|_| of_a_url) {
        Some(words) => words.into(),
        None => error.localizedDescription().to_string(),
    }
}

/// The words for an `NSURLError` code.
fn words(code: isize) -> Option<&'static str> {
    Some(match code {
        -1001 => "it took too long",
        -1003 | -1006 => "the server's name wasn't found",
        -1004 => "the connection was refused",
        -1005 => "the connection was dropped",
        -1009 => "this Mac is offline",
        -1011 | -1017 => NOT_HTTP,
        -1206..=-1200 => "its secure connection failed",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::Instant;

    use super::*;

    /// Answers each request in turn with what `answer` writes, and hands back
    /// the requests. It serves as many as `turns`.
    fn serve(
        turns: usize,
        answer: impl Fn(usize, &str, &mut TcpStream) + Send + 'static,
    ) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let server = std::thread::spawn(move || {
            (0..turns)
                .map(|turn| {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut asked = [0u8; 8192];
                    let n = stream.read(&mut asked).unwrap();
                    let asked = String::from_utf8_lossy(&asked[..n]).into_owned();
                    answer(turn, &asked, &mut stream);
                    asked
                })
                .collect()
        });
        (base, server)
    }

    fn reply(stream: &mut TcpStream, status: &str, headers: &str, body: &str) {
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }

    fn http() -> WinHttp {
        WinHttp::new(Duration::from_secs(5)).unwrap()
    }

    #[test]
    fn an_answer_comes_whole_and_nothing_of_it_is_kept() {
        let (base, server) = serve(3, |turn, _, stream| match turn {
            0 => reply(
                stream,
                "200 OK",
                "ETag: \"a\"\r\nCache-Control: max-age=9999\r\nSet-Cookie: who=me\r\n",
                "h\u{e9}llo",
            ),
            1 => reply(stream, "304 Not Modified", "", ""),
            _ => reply(stream, "404 Not Found", "", "gone"),
        });
        let http = http();
        let ask = Request::get(format!("{base}/a.ics?x=1"));
        let first = http.send(&ask).unwrap();
        assert_eq!((first.status, first.text().as_str()), (200, "h\u{e9}llo"));
        assert!(first.headers.iter().any(|(name, _)| name == "etag"));
        let again = http
            .send(&ask.clone().header("If-None-Match", "\"a\""))
            .unwrap();
        assert_eq!(
            (again.status, again.body.len()),
            (304, 0),
            "never the kept answer"
        );
        assert_eq!(http.send(&ask).unwrap().status, 404);
        let asked = server.join().unwrap();
        assert!(asked[0].starts_with("GET /a.ics?x=1 HTTP/1.1\r\n"));
        assert!(asked[1].contains("\"a\""));
        for request in asked {
            let request = request.to_lowercase();
            assert!(request.contains("user-agent: flumen\r\n"), "{request}");
            assert!(!request.contains("cookie"), "{request}");
        }
    }

    #[test]
    fn a_redirect_is_followed_but_never_from_https_to_http() {
        let (base, server) = serve(2, |turn, _, stream| match turn {
            0 => reply(stream, "302 Found", "Location: /b\r\n", ""),
            _ => reply(stream, "200 OK", "", "there"),
        });
        let found = http().send(&Request::get(format!("{base}/a"))).unwrap();
        assert_eq!((found.status, found.text().as_str()), (200, "there"));
        assert!(server.join().unwrap()[1].starts_with("GET /b "));
        for (from, to, follows) in [
            ("http", "http", true),
            ("http", "https", true),
            ("https", "https", true),
            ("https", "http", false),
            ("HTTPS", "HTTP", false),
        ] {
            let url =
                |scheme| NSURL::URLWithString(&NSString::from_str(&format!("{scheme}://a.b/")));
            assert_eq!(may_follow(url(from), url(to)), follows, "{from} to {to}");
        }
    }

    #[test]
    fn a_server_that_asks_for_a_password_gets_none() {
        // macOS asks once more before it gives up, so this server is left
        // waiting rather than joined.
        let (heard, requests) = channel();
        let (base, _) = serve(9, move |_, asked, stream| {
            heard.send(asked.to_lowercase()).unwrap();
            let asks = "WWW-Authenticate: Basic realm=\"x\"\r\n";
            reply(stream, "401 Unauthorized", asks, "");
        });
        let link = base.replace("http://", "http://me:secret@");
        assert_eq!(http().send(&Request::get(link)).unwrap().status, 401);
        let requests: Vec<String> = requests.try_iter().collect();
        assert!(!requests.is_empty());
        for request in requests {
            assert!(!request.contains("authorization"), "{request}");
        }
    }

    #[test]
    fn a_redirect_to_another_site_takes_no_sign_in_along() {
        let (other, far) = serve(1, |_, _, stream| reply(stream, "200 OK", "", "far"));
        let other = other.replace("127.0.0.1", "localhost");
        let (base, near) = serve(1, move |_, _, stream| {
            let to = format!("Location: {other}/b\r\n");
            reply(stream, "302 Found", &to, "");
        });
        let ask = Request::get(base).header("Authorization", "Bearer secret");
        assert_eq!(http().send(&ask).unwrap().text(), "far");
        assert!(near.join().unwrap()[0].contains("Bearer secret"));
        assert!(!far.join().unwrap()[0].contains("secret"));
    }

    #[test]
    fn too_much_too_slow_and_no_answer_are_errors() {
        let error = |http: &WinHttp, url: &str| http.send(&Request::get(url)).unwrap_err().0;
        let (base, server) = serve(1, |_, _, stream| {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
            let piece = vec![b'a'; 1024 * 1024];
            while stream.write_all(&piece).is_ok() {}
        });
        assert_eq!(error(&http(), &base), "the response is too large");
        server.join().unwrap();

        let started = Instant::now();
        let quick = WinHttp::within(Duration::from_secs(1), Duration::from_secs(20));
        let (base, server) = serve(1, |_, _, stream| {
            let _ = stream.read(&mut [0u8; 8]);
        });
        assert_eq!(error(&quick, &base), "it took too long", "a silent server");
        server.join().unwrap();

        let patient = WinHttp::within(Duration::from_secs(10), Duration::from_secs(1));
        let (base, server) = serve(1, |_, _, stream| {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 999\r\n\r\n");
            while stream.write_all(b"a").is_ok() {
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        assert_eq!(
            error(&patient, &base),
            "it took too long",
            "a letter at a time"
        );
        server.join().unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(9),
            "{:?}",
            started.elapsed()
        );

        let closed = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap();
        assert_eq!(
            error(&http(), &format!("http://{closed}/")),
            "the connection was refused"
        );
        assert!(error(&http(), "ftp://a.b/").starts_with("not a link"));
    }

    #[test]
    fn a_link_is_written_as_macos_takes_it() {
        for (link, written) in [
            (
                "https://a.b:443/c?d=e%20f&g=h@i",
                "https://a.b/c?d=e%20f&g=h@i",
            ),
            ("http://a.b:8080", "http://a.b:8080/"),
            ("http://[::1]:5000/x", "http://[::1]:5000/x"),
            ("https://me:secret@a.b/c#d", "https://a.b/c"),
            (
                "https://a.b/\u{e9}?f[]=\"1|2\"",
                "https://a.b/%C3%A9?f%5B%5D=%221%7C2%22",
            ),
        ] {
            let found = address(&Url::parse(link).unwrap());
            assert_eq!(found, written);
            let url = NSURL::URLWithString(&NSString::from_str(&found)).unwrap();
            assert_eq!(url.absoluteString().unwrap().to_string(), written);
        }
    }
}
