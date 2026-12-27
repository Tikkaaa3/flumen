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
/// The design's 150 ms GPU-only entrance for `Ctrl+K` Search, popovers,
/// and menus.
pub const POPOVER: Duration = crate::ui::BASE;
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

    /// Follows a value that creeps on by itself, as a timer's share of its
    /// interval does. A jump, as at Start and Reset, moves as `retarget`
    /// does. A creep is less than anyone sees, so it takes no frames, and
    /// one during a jump only moves where the jump ends. Were each creep a
    /// movement of its own, the frames it asks for would show the next one,
    /// and the drawing would never rest.
    pub fn follow(&mut self, to: f32, length: Duration, now: Instant) {
        const CREEP: f32 = 0.01;
        if (to - self.to).abs() >= CREEP {
            self.retarget(to, length, now);
        } else if self.moving(now) {
            self.to = to;
        } else {
            self.snap(to);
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

/// How far down a page scrolls before its bar slides away.
pub const BAR_HIDE_AFTER: f32 = 24.;
/// How far back up it scrolls before the bar comes back.
pub const BAR_SHOW_AFTER: f32 = 8.;
/// How long the bar takes to slide away or back: the menus' motion.
pub const BAR_SLIDE: Duration = crate::ui::BASE;

/// Draws the whole window again on the next frame when a page bar moved
/// or is moving. The pane's controls, its heading and the session's timer
/// slide with the bar but sit in other views, which would otherwise keep
/// the frame they last drew while only the page redraws as it scrolls.
pub fn redraw_bar(moved: bool, window: &gpui::Window) {
    if moved {
        window.on_next_frame(|window, _| window.refresh());
    }
}

/// A page bar that slides away while the page scrolls down, and back as it
/// scrolls up or reaches its top, unless something holds it shown.
#[derive(Clone, Copy, Debug)]
pub struct BarSlide {
    /// The scroll top last seen, in screen pixels, at the zoom then.
    last: Option<(f32, f32)>,
    /// How far the page has scrolled one way since it last turned: down
    /// counts up, up counts down.
    run: f32,
    /// Whether the scrolling alone has sent the bar away.
    away: bool,
    /// Whether the pointer is in the bar's strip at the pane's top.
    pointer: bool,
    /// How much of the bar is away: 0 shown, 1 out of sight.
    tween: Tween,
    /// That share, as this frame settled it.
    now: f32,
}

impl Default for BarSlide {
    fn default() -> Self {
        Self {
            last: None,
            run: 0.,
            away: false,
            pointer: false,
            tween: Tween::still(0.),
            now: 0.,
        }
    }
}

impl BarSlide {
    /// The page's scroll top, in screen pixels at `zoom`. A zoom change
    /// starts the count again, as it moves the top without a scroll.
    pub fn scrolled(&mut self, top: f32, zoom: f32) {
        if top <= 0.5 {
            self.away = false;
            self.run = 0.;
            self.last = Some((top, zoom));
            return;
        }
        let Some((last, was)) = self.last.replace((top, zoom)) else {
            return;
        };
        if (was - zoom).abs() > 1e-4 {
            self.run = 0.;
            return;
        }
        let delta = top - last;
        if delta > 0.01 {
            self.run = self.run.max(0.) + delta;
            if self.run >= BAR_HIDE_AFTER {
                self.away = true;
            }
        } else if delta < -0.01 {
            self.run = self.run.min(0.) + delta;
            if -self.run >= BAR_SHOW_AFTER {
                self.away = false;
            }
        }
    }

    /// Whether the pointer is in the bar's strip. Whether that changed.
    pub fn point(&mut self, inside: bool) -> bool {
        let changed = self.pointer != inside;
        self.pointer = inside;
        changed
    }

    /// Settles this frame's place: the bar slides away while the scrolling
    /// sent it and nothing (`held`, or the pointer) keeps it. Whether it
    /// still moves, so the caller asks for another frame.
    pub fn settle(&mut self, held: bool, now: Instant) -> bool {
        let to = match self.away && !held && !self.pointer {
            true => 1.,
            false => 0.,
        };
        self.tween.retarget(to, BAR_SLIDE, now);
        self.now = self.tween.value(now);
        self.tween.moving(now)
    }

    /// Shows the bar at once, with the count started again, as for a pane
    /// with no bar to hide.
    pub fn show(&mut self) {
        self.away = false;
        self.run = 0.;
        self.last = None;
        self.tween.snap(0.);
        self.now = 0.;
    }

    /// How much of the bar is away this frame: 0 shown, 1 out of sight.
    pub fn away(&self) -> f32 {
        self.now
    }
}

/// How long a pane's moving label stays after the last movement, then how
/// long it takes to fade.
pub const LABEL_STAYS: Duration = Duration::from_millis(1500);
pub const LABEL_FADES: Duration = Duration::from_millis(300);

/// When a label that says where a pane is shows: while the pane moves, and
/// a moment after.
#[derive(Default)]
pub struct MovingLabel {
    /// The scroll top, the zoom and the page last seen.
    last: Option<(f32, f32, usize)>,
    moved_at: Option<Instant>,
}

/// How a moving label shows in one frame.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum LabelShows {
    No,
    /// In full, for this long yet: no frame is due before then.
    Full(Duration),
    /// Fading, at this opacity, so the next frame draws it again.
    Fading(f32),
}

impl MovingLabel {
    /// Where the pane is this frame. A zoom change moves the top without a
    /// scroll, so it is no movement.
    pub fn seen(&mut self, top: f32, zoom: f32, page: usize, now: Instant) {
        if let Some((last, was, on)) = self.last.replace((top, zoom, page))
            && (was - zoom).abs() <= 1e-4
            && ((last - top).abs() > 0.01 || on != page)
        {
            self.moved_at = Some(now);
        }
    }

    /// How the label shows at `now`. Without `fades`, as under reduced
    /// motion, it goes at once when its time is over.
    pub fn shows(&self, now: Instant, fades: bool) -> LabelShows {
        let Some(since) = self.since_moved(now) else {
            return LabelShows::No;
        };
        if since < LABEL_STAYS {
            return LabelShows::Full(LABEL_STAYS - since);
        }
        let gone = (since - LABEL_STAYS).as_secs_f32() / LABEL_FADES.as_secs_f32();
        match fades && gone < 1. {
            true => LabelShows::Fading(1. - gone),
            false => LabelShows::No,
        }
    }

    /// How long ago the pane last moved.
    pub fn since_moved(&self, now: Instant) -> Option<Duration> {
        Some(now.saturating_duration_since(self.moved_at?))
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

    /// A session's line moves on with the clock while its frames are drawn,
    /// and comes to rest between two seconds.
    #[test]
    fn a_creeping_value_takes_no_frames_and_lets_a_jump_end() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        // 25 minutes, drawn at 60 frames a second, from a jump at Start.
        let share = |ms: u64| 0.5 + ms as f32 / 1_500_000.;
        let mut line = Tween::between(0., share(0), start, TIMER_STATE);
        for ms in (0..2_000).step_by(16) {
            line.follow(share(ms), TIMER_STATE, at(ms));
            if ms >= 180 {
                assert!(!line.moving(at(ms)), "still moving after {ms} ms");
                assert_eq!(line.value(at(ms)), share(ms));
            }
        }
    }

    #[test]
    fn a_moving_label_shows_for_a_moment_after_the_last_movement() {
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        let mut label = MovingLabel::default();
        label.seen(500., 1., 3, start);
        assert_eq!(label.shows(start, true), LabelShows::No, "just opened");
        label.seen(700., 1.25, 3, after(10));
        assert_eq!(label.shows(after(10), true), LabelShows::No, "a zoom");
        label.seen(720., 1.25, 3, after(20));
        assert_eq!(label.shows(after(20), true), LabelShows::Full(LABEL_STAYS));
        // Moving on, by the scroll or to a match on another page in view,
        // starts the time again.
        label.seen(720., 1.25, 4, after(1020));
        label.seen(720., 1.25, 4, after(2000));
        let left = Duration::from_millis(520);
        assert_eq!(label.shows(after(2000), true), LabelShows::Full(left));
        assert_eq!(label.shows(after(2520), true), LabelShows::Fading(1.));
        let LabelShows::Fading(half) = label.shows(after(2670), true) else {
            panic!("it fades");
        };
        assert!((half - 0.5).abs() < 0.01);
        assert_eq!(label.shows(after(2820), true), LabelShows::No);
        // With reduced motion it goes without a fade.
        assert_eq!(label.shows(after(2520), false), LabelShows::No);
    }

    #[test]
    fn bar_slides_away_past_the_threshold_and_back_on_a_short_scroll_up() {
        let now = Instant::now();
        let mut bar = BarSlide::default();
        bar.scrolled(0., 1.);
        bar.scrolled(20., 1.);
        bar.settle(false, now);
        assert!(bar.tween.target() < 0.5, "20 px down keeps it");
        bar.scrolled(30., 1.);
        bar.settle(false, now);
        assert_eq!(bar.tween.target(), 1.);
        // Held, it stays shown, and goes again once let go.
        bar.settle(true, now);
        assert_eq!(bar.tween.target(), 0.);
        bar.settle(false, now);
        assert_eq!(bar.tween.target(), 1.);
        bar.scrolled(25., 1.);
        bar.settle(false, now);
        assert_eq!(bar.tween.target(), 1., "5 px up keeps it away");
        bar.scrolled(21., 1.);
        bar.settle(false, now);
        assert_eq!(bar.tween.target(), 0., "9 px up brings it back");
    }

    #[test]
    fn bar_shows_at_the_top_under_the_pointer_and_across_a_zoom() {
        let now = Instant::now();
        let mut bar = BarSlide::default();
        bar.scrolled(100., 1.);
        bar.scrolled(200., 1.);
        bar.settle(false, now);
        assert_eq!(bar.tween.target(), 1.);
        assert!(bar.point(true));
        bar.settle(false, now);
        assert_eq!(bar.tween.target(), 0.);
        assert!(bar.point(false));
        // A zoom moves the top with no scroll: nothing changes.
        bar.scrolled(100., 0.5);
        bar.settle(false, now);
        assert_eq!(bar.tween.target(), 1.);
        bar.scrolled(0., 0.5);
        bar.settle(false, now);
        assert_eq!(bar.tween.target(), 0.);
    }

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
