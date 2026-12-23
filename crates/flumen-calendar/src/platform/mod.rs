//! What the calendars ask of the system they run on: HTTP, the kept
//! sign-in, random bytes, and the browser.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;
