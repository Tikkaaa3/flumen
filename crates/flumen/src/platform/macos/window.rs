//! A window of the app, as the rest of it names one.

use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// A top-level window, by its AppKit view. Opaque outside the platform
/// module. The name is the one the shared code uses for it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Hwnd(isize);

impl Hwnd {
    /// The window's view. It stays valid until GPUI destroys the window.
    pub fn of(window: &Window) -> Hwnd {
        Hwnd::try_of(window).expect("GPUI's Mac backend gives an AppKit view")
    }

    /// The window's view, or `None` where [`Hwnd::of`] would panic, such as
    /// while GPUI tears the window down. For paths that run every frame.
    pub fn try_of(window: &Window) -> Option<Hwnd> {
        match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
            Ok(RawWindowHandle::AppKit(handle)) => Some(Hwnd(handle.ns_view.as_ptr() as isize)),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn fake(n: isize) -> Hwnd {
        Hwnd(n)
    }
}
