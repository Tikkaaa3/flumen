//! Every macOS call the calendars make. Google's sign-in can't be kept on a
//! Mac yet, and says so.

use std::io::Read;

mod http;

pub use http::WinHttp;

const NOT_YET: &str = "Flumen can\u{2019}t connect Google Calendar on a Mac yet.";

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

/// The kept Google sign-in: nothing is kept on a Mac.
pub mod credential {
    use std::path::Path;

    pub fn target(data_dir: &Path) -> String {
        let full = std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.to_owned());
        format!("Flumen Google sign-in: {}", full.display())
    }

    /// There was never an older app on a Mac to take a sign-in over from.
    pub fn adopt_legacy(_data_dir: &Path, _target: &str) {}

    pub fn save(_target: &str, _secret: &str) -> Result<(), String> {
        Err(super::NOT_YET.into())
    }

    pub fn load(_target: &str) -> Option<String> {
        None
    }

    pub fn delete(_target: &str) -> Result<(), String> {
        Ok(())
    }

    /// The turn a test takes that keeps a sign-in, as on Windows.
    #[cfg(test)]
    pub(crate) static IN_CREDENTIAL_MANAGER: std::sync::Mutex<()> = std::sync::Mutex::new(());
}
