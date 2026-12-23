//! What the bridge asks of the system it runs on: the way to a running
//! Flumen, starting one, and this process's parents.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;
