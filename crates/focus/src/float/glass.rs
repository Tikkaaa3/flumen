//! The companion's material and motion: the glass colours over the app's
//! own palette, the mark, and the few tweens it plays when Windows'
//! "Animation effects" is on.

use std::f32::consts::TAU;
use std::time::Duration;

use gpui::{Bounds, Hsla, PathBuilder, Pixels, Window, canvas, point, prelude::*, px, rgb, rgba};

use crate::motion;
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
                accent_soft: rgba(0xf2545b26).into(),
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
    motion::enabled()
}

/// The bar rises in over this long.
pub const RISE: Duration = Duration::from_millis(180);
/// And changes width over this long.
pub const RESIZE: Duration = Duration::from_millis(220);
/// One calm breath of the slash while a session runs (~2.8 s cycle).
pub const BREATH: Duration = Duration::from_millis(2800);
/// One calm glow cycle of the time's-up pill (~2.2 s cycle).
pub const PULSE: Duration = Duration::from_millis(2200);
/// Paced redraw interval for slow ongoing breath/pulse (~30 fps) so active
/// breathing stays silky without burning 120–144 Hz display ticks.
pub const FRAME: Duration = Duration::from_millis(33);

pub use crate::motion::Tween;

/// The slash's opacity a time into a breath: smoothly oscillates between
/// `1.0` and `0.58` with zero discontinuity at wrap.
pub fn breath(since: Duration) -> f32 {
    let t = (since.as_secs_f32() / BREATH.as_secs_f32()).fract();
    0.79 + 0.21 * (TAU * t).cos()
}

/// Smooth symmetric glow intensity (`0.0 -> 1.0 -> 0.0`) for the time's-up
/// pill, avoiding any harsh sawtooth reset at cycle boundaries.
pub fn pulse(since: Duration) -> f32 {
    let t = (since.as_secs_f32() / PULSE.as_secs_f32()).fract();
    0.5 - 0.5 * (TAU * t).cos()
}

/// The mark: Focus's Editorial Slash (`/` + ink dot) centered inside a
/// perimeter progress rim that fills clockwise as far as `part` goes from
/// the top. On the 40 px idle disc the rim sits along the disc's outer edge,
/// giving the slash generous room; on the running pill and bar it wraps a
/// compact badge concentrically.
pub struct Mark {
    pub size: f32,
    pub part: f32,
    pub track: Hsla,
    pub ring: Hsla,
    pub slash: Hsla,
    pub dot: Hsla,
    /// Draws the perimeter track dashed (used while paused).
    pub dashed: bool,
    /// Size of the inner slash box as a share of `size`.
    pub glyph_ratio: f32,
    /// Inset from the outer edge of `size` to the center of the perimeter rim,
    /// in logical pixels.
    pub rim_inset: f32,
    /// Stroke width of the perimeter rim, in logical pixels.
    pub rim_width: f32,
}

impl Mark {
    pub fn element(self) -> impl IntoElement {
        let Mark {
            size,
            part,
            track,
            ring,
            slash,
            dot,
            dashed,
            glyph_ratio,
            rim_inset,
            rim_width,
        } = self;
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let c = bounds.center();
                let r = px((size / 2. - rim_inset).max(1.));
                let track_w = px(rim_width);
                let ring_w = px(rim_width + 0.2);
                circle(window, c, r, track_w, track, dashed);
                arc(window, c, r, ring_w, part, ring, false);
                let glyph_side = px(size * glyph_ratio);
                let glyph_bounds = Bounds::new(
                    point(c.x - glyph_side / 2., c.y - glyph_side / 2.),
                    gpui::size(glyph_side, glyph_side),
                );
                paint_slash(glyph_bounds, slash, dot, window);
            },
        )
        .size(px(size))
        .flex_none()
    }
}

/// Paints Focus's Editorial Slash (`/` + grounding ink dot) scaled cleanly to
/// `bounds`, in the app icon's proportions (its 64 px tile's slash and dot
/// on a 20 grid). The slash is built as one seamless filled capsule with
/// round ends so alpha breathing never shows darker overlaps at the tips.
pub fn paint_slash(bounds: Bounds<Pixels>, slash: Hsla, dot: Hsla, window: &mut Window) {
    let unit = bounds.size.width / 20.;
    let at = |x: f32, y: f32| point(bounds.left() + unit * x, bounds.top() + unit * y);
    if slash.a > 0. {
        capsule(window, at(12.34, 4.38), at(7.03, 15.63), unit * 2.66, slash);
    }
    if dot.a > 0. {
        let dc = at(13.59, 14.22);
        let dr = unit * 1.9;
        window.paint_quad(
            gpui::fill(
                Bounds::new(point(dc.x - dr, dc.y - dr), gpui::size(dr * 2., dr * 2.)),
                dot,
            )
            .corner_radii(dr),
        );
    }
}

/// A single closed stadium/capsule from `a` to `b` of total width `width` with
/// semicircular caps at both ends.
fn capsule(
    window: &mut Window,
    a: gpui::Point<Pixels>,
    b: gpui::Point<Pixels>,
    width: Pixels,
    color: Hsla,
) {
    let dx = f32::from(b.x - a.x);
    let dy = f32::from(b.y - a.y);
    let len = dx.hypot(dy);
    if len <= 1e-4 {
        return;
    }
    let r = width / 2.;
    let (ux, uy) = (dx / len, dy / len);
    // Counter-clockwise normal in y-down screen coordinates so both end arcs
    // sweep clockwise around the outside of the capsule.
    let (nx, ny) = (uy, -ux);
    let off = |p: gpui::Point<Pixels>, s: f32| point(p.x + r * (nx * s), p.y + r * (ny * s));
    let a1 = off(a, 1.);
    let b1 = off(b, 1.);
    let b2 = off(b, -1.);
    let a2 = off(a, -1.);
    let radii = point(r, r);
    let mut path = PathBuilder::fill();
    path.move_to(a1);
    path.line_to(b1);
    path.arc_to(radii, px(0.), false, true, b2);
    path.line_to(a2);
    path.arc_to(radii, px(0.), false, true, a1);
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn circle(
    window: &mut Window,
    c: gpui::Point<Pixels>,
    r: Pixels,
    width: Pixels,
    color: Hsla,
    dashed: bool,
) {
    arc(window, c, r, width, 1., color, dashed)
}

/// An arc from the top, clockwise, `part` of a turn long.
fn arc(
    window: &mut Window,
    c: gpui::Point<Pixels>,
    r: Pixels,
    width: Pixels,
    part: f32,
    color: Hsla,
    dashed: bool,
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
    if dashed {
        path = path.dash_array(&[px(3.), px(3.)]);
    }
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
    use std::time::Instant;

    use super::*;

    #[test]
    fn a_tween_eases_to_its_target_and_a_still_one_is_there() {
        let start = Instant::now();
        let mut tween = Tween::between(0., 100., start, Duration::from_millis(200));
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
    fn a_breath_and_pulse_cycle_smoothly_without_snapping() {
        assert!((breath(Duration::ZERO) - 1.).abs() < 1e-4);
        assert!((breath(BREATH / 2) - 0.58).abs() < 1e-4);
        assert!((breath(BREATH) - 1.).abs() < 1e-4);

        assert!(pulse(Duration::ZERO).abs() < 1e-4);
        assert!((pulse(PULSE / 2) - 1.).abs() < 1e-4);
        assert!(pulse(PULSE).abs() < 1e-4);
    }
}
