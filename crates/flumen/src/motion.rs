//! Performance-safe UI motion primitives shared across Flumen.
//!
//! Every transition in Flumen flows through this module so that:
//! - Windows' "Animation effects" setting (`platform::reduced_motion()`) is
//!   honoured everywhere, snapping straight to the end state with zero frames.
//! - Every transition is bounded in duration and stops requesting frames the
//!   instant it settles (0% idle CPU).
//! - Overlay/popover transitions touch only GPU-friendly opacity and relative
//!   visual offset (never layout widths or block/page reflow).

use std::f32::consts::PI;
use std::time::{Duration, Instant};

use gpui::{Animation, AnimationExt, AnyElement, ElementId, Hsla, IntoElement, Rgba, Styled, px};

use crate::platform;

/// Matching 150 ms flashcard flip (both in-editor and fullscreen Study).
pub const CARD_FLIP: Duration = Duration::from_millis(150);
/// Subtle 120 ms next-card settle in fullscreen Study.
pub const CARD_NEXT: Duration = Duration::from_millis(120);
/// 165 ms ease-out camera tween for Canvas zoom buttons, `Ctrl+0`, Fit, and jump-to.
pub const CAMERA: Duration = Duration::from_millis(165);
/// Subtle 120 ms GPU-only entrance for `Ctrl+K` Search, popovers, and menus.
pub const POPOVER: Duration = Duration::from_millis(120);
/// Brief 150 ms checkmark fade/pop on checklist and task completion.
pub const CHECK_POP: Duration = Duration::from_millis(150);
/// Smooth 180 ms ease-out transition for Focus timer ring and state changes.
pub const TIMER_STATE: Duration = Duration::from_millis(180);

/// Whether UI animations are enabled (Windows "Animation effects" is on).
pub fn enabled() -> bool {
    !platform::reduced_motion()
}

/// Cubic ease-out: quick start, gentle deceleration to 1.0.
pub fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    1. - (1. - t).powi(3)
}

/// Scale curve for a brief checkmark pop: starts at 0.84, rises gently to
/// ~1.10 around mid-flight, and settles cleanly to 1.00.
pub fn check_pop_scale(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    1. - 0.16 * (1. - t).powi(3) + 0.24 * (PI * t).sin() * (1. - t)
}

/// Vertical openness factor of a flipping card (`1.0 -> 0.04 -> 1.0`),
/// matching `editor::card_face::turning`.
pub fn card_flip_scale(t: f32) -> f32 {
    (1. - 2. * t.clamp(0., 1.)).abs().max(0.04)
}

/// Newly revealed text opacity during a card flip (`0.0` until edge-on at
/// `0.5`, then fading in to `1.0`), matching `editor::card_face::text_shows`.
pub fn card_flip_text_alpha(t: f32) -> f32 {
    ((t.clamp(0., 1.) - 0.5) * 2.).clamp(0., 1.)
}

/// Blends two `Hsla` colours smoothly in linear-ish RGBA space so transitions
/// between neutral grey and accent never sweep through unrelated hues.
pub fn lerp_hsla(from: Hsla, to: Hsla, t: f32) -> Hsla {
    let t = t.clamp(0., 1.);
    if t <= 0. {
        return from;
    }
    if t >= 1. {
        return to;
    }
    let a = Rgba::from(from);
    let b = Rgba::from(to);
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
    .into()
}

/// A scalar value moving from one number to another with cubic ease-out.
/// Stops completely once settled and snaps immediately under reduced motion.
#[derive(Clone, Copy, Debug)]
pub struct Tween {
    from: f32,
    to: f32,
    start: Instant,
    length: Duration,
}

impl Tween {
    /// Already settled at `to`.
    pub fn still(to: f32) -> Self {
        Self {
            from: to,
            to,
            start: Instant::now(),
            length: Duration::ZERO,
        }
    }

    /// Constructs a tween directly for deterministic unit tests.
    #[cfg(test)]
    pub fn between(from: f32, to: f32, start: Instant, length: Duration) -> Self {
        Self {
            from,
            to,
            start,
            length,
        }
    }

    /// Snaps immediately to `to` with no animation.
    pub fn snap(&mut self, to: f32) {
        self.from = to;
        self.to = to;
        self.length = Duration::ZERO;
    }

    /// Moves toward `to` from its current interpolated value over `length`,
    /// or snaps immediately when Windows reduced motion is enabled.
    pub fn retarget(&mut self, to: f32, length: Duration, now: Instant) {
        if (to - self.to).abs() < 1e-4 {
            return;
        }
        let from = self.value(now);
        if enabled() && !length.is_zero() && (to - from).abs() >= 1e-4 {
            self.from = from;
            self.to = to;
            self.start = now;
            self.length = length;
        } else {
            self.from = to;
            self.to = to;
            self.start = now;
            self.length = Duration::ZERO;
        }
    }

    pub fn value(&self, now: Instant) -> f32 {
        if !enabled() {
            return self.to;
        }
        let t = self.progress(now);
        if t >= 1. {
            return self.to;
        }
        self.from + (self.to - self.from) * ease_out_cubic(t)
    }

    pub fn target(&self) -> f32 {
        self.to
    }

    fn progress(&self, now: Instant) -> f32 {
        if self.length.is_zero() {
            return 1.;
        }
        (now.saturating_duration_since(self.start).as_secs_f32() / self.length.as_secs_f32())
            .clamp(0., 1.)
    }

    /// Whether this tween still has frames left to animate.
    pub fn moving(&self, now: Instant) -> bool {
        if !enabled() {
            return false;
        }
        self.progress(now) < 1.
    }
}

/// Wraps a popover or menu container in a subtle 120 ms GPU-only entrance
/// (opacity `0 -> 1` plus a small relative vertical settle from `from_y` px to
/// `0`). Under reduced motion returns the element untouched with zero frames.
pub fn popover_enter<E: Styled + IntoElement + 'static>(
    el: E,
    id: impl Into<ElementId>,
    from_y: f32,
) -> AnyElement {
    if !enabled() {
        return el.into_any_element();
    }
    el.with_animation(
        id,
        Animation::new(POPOVER).with_easing(ease_out_cubic),
        move |el, e| el.opacity(e).relative().top(px(from_y * (1. - e))),
    )
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_out_cubic_hits_exact_endpoints_and_decelerates() {
        assert_eq!(ease_out_cubic(-0.5), 0.);
        assert_eq!(ease_out_cubic(0.), 0.);
        assert!((ease_out_cubic(0.5) - 0.875).abs() < 1e-6);
        assert_eq!(ease_out_cubic(1.), 1.);
        assert_eq!(ease_out_cubic(2.0), 1.);
    }

    #[test]
    fn check_pop_scale_starts_small_peaks_above_one_and_settles_at_one() {
        assert!((check_pop_scale(0.) - 0.84).abs() < 1e-5);
        assert!(check_pop_scale(0.45) > 1.05);
        assert!((check_pop_scale(1.) - 1.).abs() < 1e-5);
    }

    #[test]
    fn card_flip_curves_match_in_editor_flip() {
        assert!((card_flip_scale(0.) - 1.).abs() < 1e-6);
        assert!((card_flip_scale(0.5) - 0.04).abs() < 1e-6);
        assert!((card_flip_scale(1.) - 1.).abs() < 1e-6);
        assert_eq!(card_flip_text_alpha(0.), 0.);
        assert_eq!(card_flip_text_alpha(0.5), 0.);
        assert!((card_flip_text_alpha(0.75) - 0.5).abs() < 1e-6);
        assert_eq!(card_flip_text_alpha(1.), 1.);
    }

    #[test]
    fn tween_settles_completely_after_duration() {
        let t0 = Instant::now();
        let tween = Tween {
            from: 0.,
            to: 100.,
            start: t0,
            length: Duration::from_millis(120),
        };
        assert_eq!(tween.value(t0), 0.);
        assert!(tween.value(t0 + Duration::from_millis(60)) > 80.);
        let done = t0 + Duration::from_millis(120);
        assert_eq!(tween.value(done), 100.);
        assert!(!tween.moving(done));
    }

    #[test]
    fn lerp_hsla_hits_endpoints_cleanly() {
        let a: Hsla = gpui::rgb(0x222222).into();
        let b: Hsla = gpui::rgb(0xdd4444).into();
        assert_eq!(lerp_hsla(a, b, 0.), a);
        assert_eq!(lerp_hsla(a, b, 1.), b);
        let mid = lerp_hsla(a, b, 0.5);
        assert!(mid.a > 0.99);
    }
}
