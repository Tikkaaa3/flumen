//! A window of the app, as the rest of it names one, and what Flumen does
//! to the main window: hide it as it closes, and bring it back.

use std::cell::RefCell;
use std::ptr::NonNull;

use block2::RcBlock;
use gpui::Window;
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSWindow, NSWindowDidExitFullScreenNotification, NSWindowStyleMask,
};
use objc2_foundation::{NSNotification, NSNotificationCenter};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::platform::{Applied, Effect, Effects};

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

    /// The window the view is in, hidden or not. The view's address is only
    /// compared, so for a view that is gone there is none.
    pub(super) fn window(self, app: &NSApplication) -> Option<Retained<NSWindow>> {
        app.windows().iter().find(|window| {
            window.contentView().is_some_and(|content| {
                Retained::as_ptr(&content) as isize == self.0
                    || content
                        .subviews()
                        .iter()
                        .any(|view| Retained::as_ptr(&view) as isize == self.0)
            })
        })
    }

    #[cfg(test)]
    pub fn fake(n: isize) -> Hwnd {
        Hwnd(n)
    }
}

/// What the notification center knows an observer by.
type Observer = Retained<ProtocolObject<dyn NSObjectProtocol>>;

thread_local! {
    /// Hears the main window leave full screen, to hide it then.
    static HIDES_LATER: RefCell<Option<Observer>> = const { RefCell::new(None) };
}

/// Runs the effects in order. Main thread only, once the GPUI `App` is no
/// longer borrowed. The companion's effects do nothing: it has no windows
/// here.
pub fn apply(effects: Effects) -> Applied {
    let mut applied = Applied::default();
    let Some(app) = MainThreadMarker::new().map(NSApplication::sharedApplication) else {
        return applied;
    };
    for effect in effects.0 {
        match effect {
            Effect::Hide(hwnd) => {
                if let Some(window) = hwnd.window(&app) {
                    hide(&window);
                }
            }
            Effect::Show(hwnd) | Effect::BringBack(hwnd) => {
                if let Some(window) = hwnd.window(&app) {
                    show(&window);
                }
            }
            Effect::Foreground(hwnd) => {
                applied.foreground = Some(hwnd.window(&app).is_some_and(|window| {
                    #[expect(
                        deprecated,
                        reason = "the newer call only asks, and is ignored while another app is in front"
                    )]
                    app.activateIgnoringOtherApps(true);
                    window.makeKeyAndOrderFront(None);
                    window.isKeyWindow()
                }));
            }
            Effect::Seat { .. } | Effect::Move { .. } | Effect::Shape { .. } => {}
        }
    }
    applied
}

/// Takes the window off the screen. One in full screen leaves that first:
/// hidden there, it would leave its empty black screen behind.
fn hide(window: &NSWindow) {
    if !window.styleMask().contains(NSWindowStyleMask::FullScreen) {
        window.orderOut(None);
        return;
    }
    let left = RcBlock::new(|note: NonNull<NSNotification>| {
        stop_hiding_later();
        // SAFETY: the notification is valid for the call, and its object is
        // the window. It hides once AppKit is done with full screen.
        unsafe {
            if let Some(window) = note.as_ref().object() {
                let _: () = msg_send![
                    &*window,
                    performSelectorOnMainThread: sel!(orderOut:),
                    withObject: std::ptr::null::<NSWindow>(),
                    waitUntilDone: false,
                ];
            }
        }
    });
    // SAFETY: a window's notification, for this window, heard where it is
    // sent, on the main thread.
    let observer = unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSWindowDidExitFullScreenNotification),
            Some(window),
            None,
            &left,
        )
    };
    stop_hiding_later();
    HIDES_LATER.set(Some(observer));
    window.toggleFullScreen(None);
}

fn stop_hiding_later() {
    if let Some(observer) = HIDES_LATER.take() {
        // SAFETY: what the center gave out for this observer.
        unsafe { NSNotificationCenter::defaultCenter().removeObserver(observer.as_ref()) };
    }
}

/// Puts the window back on the screen, out of the Dock too, without taking
/// the keys from another app.
fn show(window: &NSWindow) {
    stop_hiding_later();
    if window.isMiniaturized() {
        window.deminiaturize(None);
    } else if !window.isVisible() {
        window.orderFront(None);
    }
}

/// Whether the window is off the screen and not in the Dock either.
pub fn is_hidden(hwnd: Hwnd) -> bool {
    MainThreadMarker::new()
        .and_then(|main| hwnd.window(&NSApplication::sharedApplication(main)))
        .is_some_and(|window| !window.isVisible() && !window.isMiniaturized())
}

/// Whether the window is closed or in the Dock. The menu bar still works
/// then, and what is picked there needs the window.
pub fn out_of_sight(hwnd: Hwnd) -> bool {
    MainThreadMarker::new()
        .and_then(|main| hwnd.window(&NSApplication::sharedApplication(main)))
        .is_some_and(|window| !window.isVisible())
}

/// Asks the window to close as its red button does, once this turn of the
/// main thread is over. False for a window that is gone.
pub fn request_close(hwnd: Hwnd) -> bool {
    let window = MainThreadMarker::new()
        .and_then(|main| hwnd.window(&NSApplication::sharedApplication(main)));
    if let Some(window) = &window {
        // SAFETY: `performClose:` takes any sender, none here.
        let _: () = unsafe {
            msg_send![
                &**window,
                performSelectorOnMainThread: sel!(performClose:),
                withObject: std::ptr::null::<NSWindow>(),
                waitUntilDone: false,
            ]
        };
    }
    window.is_some()
}
