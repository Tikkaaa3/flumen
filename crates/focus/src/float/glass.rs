//! The companion's material and motion: the glass colours over the app's
//! own palette, the mark, and the few tweens it plays when Windows'
//! "Animation effects" is on.

use std::f32::consts::TAU;
use std::time::{Duration, Instant};

use gpui::{Hsla, PathBuilder, Pixels, Window, canvas, point, prelude::*, px, rgb, rgba};

use crate::platform;
use crate::theme::Theme;

/// The glass's tint over what is behind it, and the colours on it.
#[derive(Clone, Copy)]
pub struct Glass {
    pub fill: Hsla,
    /// The 1 px light edge.
    pub edge: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    /// The ring's track.
    pub track: Hsla,
    /// A key cap's fill, such as the `↵` chip.
    pub key: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub accent: Hsla,
    pub accent_soft: Hsla,
    pub on_accent: Hsla,
}

impl Glass {
    /// Over Windows' Acrylic the tint is 78% opaque in dark and 82% in
    /// light. Where Acrylic is not there to blur what is behind, it is
    /// thicker, so text behind never shows through.
    pub fn of(theme: &Theme) -> Glass {
        let acrylic = platform::acrylic();
        let dark_fill = if acrylic { 0x1e1e22c7 } else { 0x1e1e22eb };
        let light_fill = if acrylic { 0xffffffd1 } else { 0xffffffeb };
        if theme.dark {
            Glass {
                fill: rgba(dark_fill).into(),
                edge: rgba(0xffffff1f).into(),
                text: rgb(0xf2f2f5).into(),
                muted: rgb(0xb0b0ba).into(),
                faint: rgb(0x8f8f99).into(),
                track: rgba(0xffffff2e).into(),
                key: rgba(0xffffff17).into(),
                hover: rgba(0xffffff14).into(),
                selected: rgba(0xffffff1a).into(),
                accent: theme.accent,
                accent_soft: rgba(0xff6b6b26).into(),
                on_accent: theme.on_accent,
            }
        } else {
            Glass {
                fill: rgba(light_fill).into(),
                edge: rgba(0x00000017).into(),
                text: rgb(0x18181b).into(),
                muted: rgb(0x50505a).into(),
                faint: rgb(0x64646e).into(),
                track: rgba(0x00000021).into(),
                key: rgba(0x0000000f).into(),
                hover: rgba(0x0000000d).into(),
                selected: rgba(0x00000012).into(),
                accent: theme.accent,
                accent_soft: rgba(0xd42f2f17).into(),
                on_accent: theme.on_accent,
            }
        }
    }
}

/// Whether the companion may move: Windows' "Animation effects" is on.
/// Read when a motion would start, so a change in Settings counts from the
/// next one.
pub fn animates() -> bool {
    !platform::reduced_motion()
}

/// The bar rises in over this long.
pub const RISE: Duration = Duration::from_millis(180);
/// And changes width over this long.
pub const RESIZE: Duration = Duration::from_millis(220);
/// One breath of the dot while a session runs.
pub const BREATH: Duration = Duration::from_millis(1600);
/// How often a breathing dot or a pulsing pill is drawn again.
pub const FRAME: Duration = Duration::from_millis(50);

/// A value moving from one number to another, easing out.
#[derive(Clone, Copy, Debug)]
pub struct Tween {
    from: f32,
    to: f32,
    start: Instant,
    length: Duration,
}

impl Tween {
    /// Already at `to`.
    pub fn still(to: f32) -> Tween {
        Tween {
            from: to,
            to,
            start: Instant::now(),
            length: Duration::ZERO,
        }
    }

    /// To `to` from wherever it is now, over `length`, or at once when
    /// Windows asks for no motion.
    pub fn retarget(&mut self, to: f32, length: Duration, now: Instant) {
        if to == self.to {
            return;
        }
        let from = self.value(now);
        *self = if animates() {
            Tween {
                from,
                to,
                start: now,
                length,
            }
        } else {
            Tween::still(to)
        };
    }

    pub fn value(&self, now: Instant) -> f32 {
        let t = self.progress(now);
        let eased = 1. - (1. - t).powi(3);
        self.from + (self.to - self.from) * eased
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

    pub fn moving(&self, now: Instant) -> bool {
        self.progress(now) < 1.
    }
}

/// The dot's opacity a time into a breath: full, down to 0.3, and back.
pub fn breath(since: Duration) -> f32 {
    let t = since.as_secs_f32() / BREATH.as_secs_f32();
    0.65 + 0.35 * (TAU * t).cos()
}

/// How far a soft pulse has spread a time into it, from 0 to 1, as the
/// time's-up pill pulses.
pub fn pulse(since: Duration) -> f32 {
    (since.as_secs_f32() / BREATH.as_secs_f32()).fract()
}

/// The mark: a dot inside a ring, and the ring filled as far as `part`
/// goes from the top, clockwise. `size` is the mark's side; the ring and
/// the dot keep the demo's proportions, 8 and 3 of 20.
pub struct Mark {
    pub size: f32,
    pub part: f32,
    pub track: Hsla,
    pub ring: Hsla,
    pub dot: Hsla,
}

impl Mark {
    pub fn element(self) -> impl IntoElement {
        let Mark {
            size,
            part,
            track,
            ring,
            dot,
        } = self;
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let unit = size / 20.;
                let c = bounds.center();
                let r = px(8. * unit);
                circle(window, c, r, px(1.6 * unit), track);
                arc(window, c, r, px(1.8 * unit), part, ring);
                let d = px(3. * unit);
                window.paint_quad(
                    gpui::fill(
                        gpui::Bounds::new(point(c.x - d, c.y - d), gpui::size(d * 2., d * 2.)),
                        dot,
                    )
                    .corner_radii(d),
                );
            },
        )
        .size(px(size))
        .flex_none()
    }
}

fn circle(window: &mut Window, c: gpui::Point<Pixels>, r: Pixels, width: Pixels, color: Hsla) {
    arc(window, c, r, width, 1., color)
}

/// An arc from the top, clockwise, `part` of a turn long.
fn arc(
    window: &mut Window,
    c: gpui::Point<Pixels>,
    r: Pixels,
    width: Pixels,
    part: f32,
    color: Hsla,
) {
    if part <= 0. || color.a <= 0. {
        return;
    }
    let at = |turn: f32| {
        let angle = TAU * turn;
        point(c.x + r * angle.sin(), c.y - r * angle.cos())
    };
    let radii = point(r, r);
    let mut path = PathBuilder::stroke(width);
    path.move_to(at(0.));
    if part >= 1. {
        path.arc_to(radii, px(0.), false, true, at(0.5));
        path.arc_to(radii, px(0.), false, true, at(0.));
        path.close();
    } else {
        path.arc_to(radii, px(0.), part > 0.5, true, at(part));
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tween_eases_to_its_target_and_a_still_one_is_there() {
        let start = Instant::now();
        let mut tween = Tween {
            from: 0.,
            to: 100.,
            start,
            length: Duration::from_millis(200),
        };
        assert_eq!(tween.value(start), 0.);
        let mid = tween.value(start + Duration::from_millis(100));
        assert!(mid > 50. && mid < 100., "eases out: {mid}");
        assert_eq!(tween.value(start + Duration::from_millis(300)), 100.);
        assert!(!tween.moving(start + Duration::from_millis(200)));
        tween = Tween::still(7.);
        assert_eq!(tween.value(start), 7.);
        assert!(!tween.moving(start));
    }

    #[test]
    fn a_breath_goes_from_full_to_faint_and_back() {
        assert!((breath(Duration::ZERO) - 1.).abs() < 1e-4);
        assert!((breath(BREATH / 2) - 0.3).abs() < 1e-4);
        assert!((breath(BREATH) - 1.).abs() < 1e-4);
    }
}
