//! Windows shutdown, restart and sign-out while saves fail. GPUI answers
//! `WM_QUERYENDSESSION` with yes and exits on `WM_ENDSESSION`, so a session
//! end would drop the changes not saved yet without a word. The main
//! window refuses it instead: when saves are failing, or a last save fails
//! or doesn't finish in time now, it gives Windows a reason to show and
//! asks the app for the quit bar. It also refuses while text is typed in a
//! field that only reaches the note when it closes, such as the companion
//! bar or a label ([`HeldInput`]), and the app keeps that text then. The
//! query can't wait for the `App`, which may be borrowed, so a count says
//! whether such text is held. Windows still lets the person end the
//! session anyway.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
use windows::Win32::UI::Shell::{
    DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{WM_NCDESTROY, WM_QUERYENDSESSION};
use windows::core::HSTRING;

use super::desk::Hwnd;
use super::tray::{OsEvent, OsSender};

/// What Windows shows beside Flumen on its "apps are preventing shutdown"
/// screen, in the language in use.
fn reason(wait: Wait) -> &'static str {
    match wait {
        Wait::Unsaved => crate::i18n::tr(
            "Flumen can’t save your latest changes. Ending the session now loses them.",
        ),
        Wait::Held => {
            crate::i18n::tr("Flumen is saving text you were typing. Try again in a moment.")
        }
    }
}

/// Whether saves are failing. Windows asks at any point, even while the
/// app is busy, so the answer can't wait for the `App`.
static SAVES_FAILING: AtomicBool = AtomicBool::new(false);
/// The window holding the reason, or 0.
static REASON_ON: AtomicIsize = AtomicIsize::new(0);
/// How many fields hold typed text that reaches its note only when the
/// field closes.
static HELD: AtomicUsize = AtomicUsize::new(0);

/// Held while a field holds typed text that reaches its note only when the
/// field closes or the app quits, such as the companion bar's capture or a
/// canvas label: a session end waits until the app has kept it.
#[must_use]
pub struct HeldInput(());

impl HeldInput {
    pub fn new() -> Self {
        HELD.fetch_add(1, Ordering::Relaxed);
        HeldInput(())
    }
}

impl Drop for HeldInput {
    fn drop(&mut self) {
        HELD.fetch_sub(1, Ordering::Relaxed);
    }
}

fn input_held() -> bool {
    HELD.load(Ordering::Relaxed) > 0
}

/// Called as the save health changes. Saving again takes the reason away.
pub fn set_saves_failing(failing: bool) {
    SAVES_FAILING.store(failing, Ordering::Relaxed);
    if !failing {
        clear_reason();
    }
}

/// The app kept what Windows was told to wait for, and saved it: the
/// reason goes, and the next query may end the session.
pub fn session_end_saved() {
    clear_reason();
}

fn clear_reason() {
    let hwnd = REASON_ON.swap(0, Ordering::Relaxed);
    if hwnd != 0 {
        // SAFETY: a failure only means the window or its reason is gone.
        let _ = unsafe { ShutdownBlockReasonDestroy(HWND(hwnd as *mut _)) };
    }
}

/// Why a session end waits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Wait {
    /// Changes may not be in the file: saves are failing, or the last save
    /// failed or didn't finish in time.
    Unsaved,
    /// Saves work, but a field holds text not in its note yet.
    Held,
}

/// Whether a session end must wait for the person, and why. The last save
/// runs each time saves seem fine, so a save that was only slow before
/// lets a later query through. Nothing here marks saves failing: only the
/// writer's events do.
fn session_end_waits(
    failing: bool,
    held: bool,
    last_save_fails: impl FnOnce() -> bool,
) -> Option<Wait> {
    if failing || last_save_fails() {
        Some(Wait::Unsaved)
    } else if held {
        Some(Wait::Held)
    } else {
        None
    }
}

struct Guard {
    /// Waits for what is queued to reach the file; true when that failed
    /// or didn't finish in time.
    last_save: Box<dyn Fn() -> bool>,
    /// Whether a field holds text not in its note yet.
    held: Box<dyn Fn() -> bool>,
    events: OsSender,
}

/// Has `hwnd` refuse a Windows session end while saves fail or text is
/// held, as above, sending `OsEvent::SessionEndRefused` so the app keeps
/// that text, saves, and shows the quit bar if the save fails. `last_save`
/// must not need the `App`: Windows may ask while it is borrowed. A second
/// call for the same window changes nothing. Main thread only, like the
/// window.
pub fn guard_session_end(hwnd: Hwnd, events: OsSender, last_save: impl Fn() -> bool + 'static) {
    guard_session_end_with(hwnd, events, last_save, input_held);
}

fn guard_session_end_with(
    hwnd: Hwnd,
    events: OsSender,
    last_save: impl Fn() -> bool + 'static,
    held: impl Fn() -> bool + 'static,
) {
    const ID: usize = 1;
    unsafe extern "system" fn watch(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        id: usize,
        guard: usize,
    ) -> LRESULT {
        // SAFETY: `guard` is the box `guard_session_end` leaked for this
        // window. It is freed once, on WM_NCDESTROY, the window's last
        // message, after the subclass is removed.
        unsafe {
            match message {
                WM_QUERYENDSESSION => {
                    let guard = &*(guard as *const Guard);
                    let failing = SAVES_FAILING.load(Ordering::Relaxed);
                    match session_end_waits(failing, (guard.held)(), || (guard.last_save)()) {
                        Some(wait) => {
                            if ShutdownBlockReasonCreate(hwnd, &HSTRING::from(reason(wait))).is_ok()
                            {
                                REASON_ON.store(hwnd.0 as isize, Ordering::Relaxed);
                            }
                            guard.events.send(OsEvent::SessionEndRefused);
                            return LRESULT(0);
                        }
                        // Nothing waits any more: an earlier reason goes.
                        None => clear_reason(),
                    }
                }
                WM_NCDESTROY => {
                    let _ = RemoveWindowSubclass(hwnd, Some(watch), id);
                    if REASON_ON.load(Ordering::Relaxed) == hwnd.0 as isize {
                        REASON_ON.store(0, Ordering::Relaxed);
                    }
                    drop(Box::from_raw(guard as *mut Guard));
                }
                _ => {}
            }
            DefSubclassProc(hwnd, message, wparam, lparam)
        }
    }
    if !hwnd.is_ours() {
        return;
    }
    let guard = Guard {
        last_save: Box::new(last_save),
        held: Box::new(held),
        events,
    };
    // SAFETY: the window is this process's and lives on this thread. The
    // box is freed by `watch` on WM_NCDESTROY, or here when the subclass is
    // refused.
    unsafe {
        if GetWindowSubclass(hwnd.raw(), Some(watch), ID, None).as_bool() {
            return;
        }
        let guard = Box::into_raw(Box::new(guard));
        if !SetWindowSubclass(hwnd.raw(), Some(watch), ID, guard as usize).as_bool() {
            drop(Box::from_raw(guard));
        }
    }
}

/// Asks `hwnd` what Windows asks every window at a shutdown, restart or
/// sign-out, and says whether it lets the session end. For replays: only
/// the `WM_ENDSESSION` that follows a real query ends anything, and this
/// never sends it. Main thread only, outside any window update, as the
/// window answers at once.
pub fn ask_session_end(hwnd: Hwnd) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::SendMessageW;
    if !hwnd.is_ours() {
        return true;
    }
    // SAFETY: sends the query to this process's own window, on its thread.
    unsafe { SendMessageW(hwnd.raw(), WM_QUERYENDSESSION, None, None) }.0 != 0
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use windows::Win32::System::Shutdown::ShutdownBlockReasonQuery;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_EX_STYLE, WINDOW_STYLE,
    };
    use windows::core::{PWSTR, w};

    use super::*;

    #[test]
    fn a_session_end_waits_while_saves_fail_or_text_is_held() {
        assert_eq!(session_end_waits(false, false, || false), None);
        // The last save failed or didn't finish in time.
        assert_eq!(
            session_end_waits(false, false, || true),
            Some(Wait::Unsaved)
        );
        // Failing already: no save is tried, the answer is to wait.
        assert_eq!(
            session_end_waits(true, false, || unreachable!()),
            Some(Wait::Unsaved)
        );
        // Saves work, and a field holds text not in its note yet.
        assert_eq!(session_end_waits(false, true, || false), Some(Wait::Held));
        // Both: the save problem is the reason Windows shows.
        assert_eq!(session_end_waits(false, true, || true), Some(Wait::Unsaved));
    }

    #[test]
    fn held_input_counts_while_it_lives() {
        // Other tests may hold input at the same time, so this counts from
        // where it starts.
        let before = HELD.load(Ordering::Relaxed);
        let one = HeldInput::new();
        let two = HeldInput::new();
        assert!(HELD.load(Ordering::Relaxed) >= before + 2);
        drop(one);
        drop(two);
    }

    /// A real hidden window gets the message Windows sends at a session
    /// end, and answers it; nothing ends the session here.
    #[test]
    fn the_window_refuses_a_session_end_with_a_reason_while_saves_fail() {
        // SAFETY: a plain hidden window of a system class, on this thread,
        // destroyed at the end of the test.
        let raw = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                None,
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        let hwnd = Hwnd::fake(raw.0 as isize);
        let (tx, rx) = async_channel::unbounded::<OsEvent>();
        let fails = Rc::new(Cell::new(false));
        let saves = Rc::new(Cell::new(0));
        let held = Rc::new(Cell::new(false));
        let (fails_in, saves_in, held_in) = (fails.clone(), saves.clone(), held.clone());
        guard_session_end_with(
            hwnd,
            OsSender::new(tx.clone()),
            move || {
                saves_in.set(saves_in.get() + 1);
                fails_in.get()
            },
            move || held_in.get(),
        );
        // A second guard is ignored: one answer, one last save.
        guard_session_end(hwnd, OsSender::new(tx), || true);
        // SAFETY: sends the query to this thread's own window.
        let ask = || unsafe { SendMessageW(raw, WM_QUERYENDSESSION, None, None) }.0;
        let reason = || {
            let mut buf = [0u16; 256];
            let mut len = buf.len() as u32;
            // SAFETY: the buffer and its length match.
            unsafe { ShutdownBlockReasonQuery(raw, Some(PWSTR(buf.as_mut_ptr())), &mut len) }
                .ok()
                .map(|()| {
                    String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(0)])
                })
        };

        set_saves_failing(false);
        // Saves fine, and the last save works: the session may end.
        assert_eq!(ask(), 1);
        assert_eq!(saves.get(), 1);
        assert!(rx.try_recv().is_err());
        assert_eq!(reason(), None);

        // The last save fails or times out now: refused, with the reason,
        // and the app hears of it.
        fails.set(true);
        assert_eq!(ask(), 0);
        assert_eq!(reason().as_deref(), Some(super::reason(Wait::Unsaved)));
        assert_eq!(rx.try_recv().ok(), Some(OsEvent::SessionEndRefused));

        // Not marked failing by that: the next query saves again, refused
        // while that save still fails.
        assert_eq!(ask(), 0);
        assert_eq!(saves.get(), 3);
        assert_eq!(rx.try_recv().ok(), Some(OsEvent::SessionEndRefused));

        // A save that was only slow has finished: with no event from the
        // writer, the next query saves, passes, and takes the reason away.
        fails.set(false);
        assert_eq!(ask(), 1);
        assert_eq!(saves.get(), 4);
        assert_eq!(reason(), None);
        assert!(rx.try_recv().is_err());

        // Failing by the writer's event: refused without a save.
        set_saves_failing(true);
        assert_eq!(ask(), 0);
        assert_eq!(saves.get(), 4);
        assert_eq!(rx.try_recv().ok(), Some(OsEvent::SessionEndRefused));
        set_saves_failing(false);
        assert_eq!(reason(), None);

        // Text held in a field: refused with its own reason, so the app
        // keeps it; once it has, the app takes the reason away.
        held.set(true);
        assert_eq!(ask(), 0);
        assert_eq!(reason().as_deref(), Some(super::reason(Wait::Held)));
        assert_eq!(rx.try_recv().ok(), Some(OsEvent::SessionEndRefused));
        held.set(false);
        session_end_saved();
        assert_eq!(reason(), None);
        assert_eq!(ask(), 1);

        // SAFETY: the test's own window.
        unsafe { DestroyWindow(raw) }.unwrap();
        assert_eq!(REASON_ON.load(Ordering::Relaxed), 0);
    }
}
