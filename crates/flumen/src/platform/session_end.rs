//! What a quit that comes from outside the app has to wait for: a Windows
//! shutdown or sign-out, or a Mac's Quit in the Dock, log out or shutdown.
//! The system asks at any point, even while the app is busy, so the answer
//! can't wait for the `App`, which may be borrowed: what it needs is kept
//! here. How each system asks is in its own folder.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Whether saves are failing.
static SAVES_FAILING: AtomicBool = AtomicBool::new(false);
/// How many fields hold typed text that reaches its note only when the
/// field closes.
static HELD: AtomicUsize = AtomicUsize::new(0);

pub(super) fn note_saves_failing(failing: bool) {
    SAVES_FAILING.store(failing, Ordering::Relaxed);
}

pub(super) fn saves_failing() -> bool {
    SAVES_FAILING.load(Ordering::Relaxed)
}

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

pub(super) fn input_held() -> bool {
    HELD.load(Ordering::Relaxed) > 0
}

/// Why a session end waits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Wait {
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
pub(super) fn session_end_waits(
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

#[cfg(test)]
mod tests {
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
}
