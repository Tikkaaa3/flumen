//! Every macOS call the calendars make.

use std::io::Read;

pub mod credential;
mod http;

pub use http::WinHttp;

/// Bytes from the system's own random number generator.
pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; n];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut random| random.read_exact(&mut bytes))
        .expect("the system random number generator failed");
    bytes
}

/// Opens `url` in the default browser.
pub fn open_browser(url: &str) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://127.0.0.1")) {
        return Err("not a web address".into());
    }
    match std::process::Command::new("/usr/bin/open")
        .arg(url)
        .status()
    {
        Ok(done) if done.success() => Ok(()),
        _ => Err("macOS couldn\u{2019}t open the browser".into()),
    }
}
