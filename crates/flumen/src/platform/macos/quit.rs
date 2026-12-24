//! A quit that comes from outside Flumen: Quit in the Dock's menu, a log
//! out, a restart, or a shutdown. The system asks the app's delegate first.
//! GPUI's delegate has no answer to that, so the app would end there and
//! then, and lose the changes not saved yet without a word. Flumen gives
//! the delegate the answer: when saves are failing, a last save fails or
//! doesn't finish in time, or a field holds text not in its note yet
//! (`HeldInput`), the quit waits while the app keeps and saves what it
//! holds. Then the app quits, or stays open with the quit bar. Flumen's own
//! ways to quit ask before they get here, so they always pass.

use std::cell::{Cell, RefCell};

use objc2::ffi::class_addMethod;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_app_kit::{NSApplication, NSApplicationTerminateReply};
use objc2_foundation::NSAppleEventManager;

use super::Hwnd;
use crate::platform::session_end::{
    input_held, note_saves_failing, saves_failing, session_end_waits,
};
use crate::platform::{OsEvent, OsSender};

struct Guard {
    /// Waits for what is queued to reach the file; true when that failed
    /// or didn't finish in time.
    last_save: Box<dyn Fn() -> bool>,
    events: OsSender,
}

impl Guard {
    /// Whether a quit has to wait now. If so the app hears of it, and says
    /// with [`session_end_answered`] when it is done.
    fn waits(&self, held: bool) -> bool {
        let wait = session_end_waits(saves_failing(), held, || (self.last_save)());
        if wait.is_some() {
            self.events.send(OsEvent::SessionEndRefused);
        }
        wait.is_some()
    }
}

thread_local! {
    static GUARD: RefCell<Option<Guard>> = const { RefCell::new(None) };
    /// The system was told to wait, and has no answer yet.
    static ANSWER_DUE: Cell<bool> = const { Cell::new(false) };
}

/// Called as the save health changes.
pub fn set_saves_failing(failing: bool) {
    note_saves_failing(failing);
}

/// Has a quit from outside wait while saves fail or text is held, as above.
/// `last_save` must not need the `App`, which may be borrowed. The guard is
/// the whole app's, whatever the window, and a second call changes nothing.
/// Main thread only.
pub fn guard_session_end(_: Hwnd, events: OsSender, last_save: impl Fn() -> bool + 'static) {
    GUARD.with_borrow_mut(|guard| {
        if guard.is_none() {
            *guard = Some(Guard {
                last_save: Box::new(last_save),
                events,
            });
            answer_for_the_delegate();
        }
    });
}

/// The app is done with a quit the system was told to wait for. With all
/// `saved` it goes on, and a log out with it. Otherwise it is called off:
/// Flumen stays open and asks.
pub fn session_end_answered(saved: bool) {
    if ANSWER_DUE.take()
        && let Some(main) = MainThreadMarker::new()
    {
        NSApplication::sharedApplication(main).replyToApplicationShouldTerminate(saved);
    }
}

/// Asks what the system asks at a quit from outside, and says whether it
/// may go on at once. For replays: nothing quits.
pub fn ask_session_end(_: Hwnd) -> bool {
    !must_wait()
}

fn must_wait() -> bool {
    GUARD.with_borrow(|guard| {
        guard
            .as_ref()
            .is_some_and(|guard| guard.waits(input_held()))
    })
}

/// `applicationShouldTerminate:`. While it waits, AppKit runs the app from
/// inside this quit, and the app's answer comes over the main queue. The
/// system's quit event arrives outside that queue. A dialog that ran its
/// own loop from a block on the queue would let the event in there, and the
/// answer could then never come.
extern "C-unwind" fn should_terminate(
    _: &AnyObject,
    _: Sel,
    _: *mut AnyObject,
) -> NSApplicationTerminateReply {
    if asked_from_outside() && must_wait() {
        // It would cover the question the app may ask.
        super::dialogs::cancel_open();
        ANSWER_DUE.set(true);
        NSApplicationTerminateReply::TerminateLater
    } else {
        NSApplicationTerminateReply::TerminateNow
    }
}

/// The Dock, a log out and a shutdown all send the app a quit event, and
/// the app's own quit runs without one.
fn asked_from_outside() -> bool {
    const CORE_EVENT: u32 = u32::from_be_bytes(*b"aevt");
    const QUIT: u32 = u32::from_be_bytes(*b"quit");
    let Some(event) = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent() else {
        return false;
    };
    // SAFETY: both take nothing and give a four-letter code.
    let (class, id): (u32, u32) =
        unsafe { (msg_send![&*event, eventClass], msg_send![&*event, eventID]) };
    (class, id) == (CORE_EVENT, QUIT)
}

/// Adds the method to the class of GPUI's delegate, if it has none.
fn answer_for_the_delegate() {
    let Some(delegate) =
        MainThreadMarker::new().and_then(|main| NSApplication::sharedApplication(main).delegate())
    else {
        return;
    };
    // SAFETY: a delegate is an object.
    let class = unsafe { &*Retained::as_ptr(&delegate).cast::<AnyObject>() }.class();
    // SAFETY: `should_terminate` is what the type string says: it takes the
    // application and gives an `NSUInteger`. The class is GPUI's own, made
    // for this one delegate, and only the main thread asks it anything.
    let added = unsafe {
        let answer: extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> _ = should_terminate;
        class_addMethod(
            std::ptr::from_ref::<AnyClass>(class).cast_mut(),
            sel!(applicationShouldTerminate:),
            std::mem::transmute::<
                extern "C-unwind" fn(
                    &AnyObject,
                    Sel,
                    *mut AnyObject,
                ) -> NSApplicationTerminateReply,
                Imp,
            >(answer),
            c"Q@:@".as_ptr(),
        )
    };
    if !added.as_bool() {
        eprintln!("flumen: a quit from the Dock won't wait for unsaved changes");
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;

    #[test]
    fn a_quit_from_outside_waits_until_everything_is_in_the_file() {
        let (tx, rx) = async_channel::unbounded::<OsEvent>();
        let fails = Rc::new(Cell::new(false));
        let fails_now = fails.clone();
        let guard = Guard {
            last_save: Box::new(move || fails_now.get()),
            events: OsSender::new(tx),
        };
        assert!(!guard.waits(false), "all is saved");
        assert!(rx.try_recv().is_err());

        // The app is told each time it must do something.
        fails.set(true);
        assert!(guard.waits(false), "the last save fails");
        assert_eq!(rx.try_recv().ok(), Some(OsEvent::SessionEndRefused));
        fails.set(false);
        assert!(guard.waits(true), "a field holds text");
        assert_eq!(rx.try_recv().ok(), Some(OsEvent::SessionEndRefused));
        assert!(!guard.waits(false), "and both are over");
        assert!(rx.try_recv().is_err());
    }
}
