//! What the calendars ask of the system they run on: HTTP, the kept
//! sign-in, random bytes, and the browser.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
pub use self::macos::*;
#[cfg(windows)]
pub use self::windows::*;
