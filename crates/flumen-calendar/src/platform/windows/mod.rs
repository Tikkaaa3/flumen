//! Every Windows call the calendars make.

pub mod credential;
mod http;

pub use http::WinHttp;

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
