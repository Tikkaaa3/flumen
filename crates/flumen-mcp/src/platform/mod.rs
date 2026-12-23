//! What the bridge asks of the system it runs on: the way to a running
//! Flumen, starting one, and this process's parents.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
pub use self::macos::*;
#[cfg(windows)]
pub use self::windows::*;
