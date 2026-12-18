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
    /// The companion's edge in two tones: a dark line outside and a light
    /// one inside it, so the disc holds on a wallpaper of either kind.
    pub rim_out: Hsla,
    pub rim_in: Hsla,
    /// The one calm colour a break wears in place of the logo's colours.
    pub calm: Hsla,
    /// The glass is light, so the logo's colours take their deeper set.
    pub deep: bool,
    /// How strongly the logo's colours wash the time's-up pill.
    pub wash: f32,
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
                rim_out: rgba(0x0000009e).into(),
                rim_in: rgba(0xffffff1f).into(),
                calm: rgb(0x3ce4d0).into(),
                deep: false,
                wash: 0.17,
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
                rim_out: rgba(0x14182833).into(),
                rim_in: rgba(0xffffffcc).into(),
                calm: rgb(0x0fa697).into(),
                deep: true,
                wash: 0.13,
            }
        }
    }

    /// The logo's colours at full strength on this glass.
    pub fn hue(&self) -> Hue {
        Hue {
            live: 1.,
            rest: self.faint,
            calm: None,
            deep: self.deep,
            alpha: 1.,
        }
    }
}

/// How the logo's colours show on a mark: all of them while it is live, one
/// calm colour for a break, and a quiet grey as `live` falls to 0.
#[derive(Clone, Copy)]
pub struct Hue {
    /// 1 shows the colours, 0 shows `rest`, and between them a blend.
    pub live: f32,
    pub rest: Hsla,
    /// One colour in place of the logo's five.
    pub calm: Option<Hsla>,
    /// The deeper set, for light glass.
    pub deep: bool,
    pub alpha: f32,
}

impl Hue {
    /// The same colours at `by` times the strength.
    pub fn faded(self, by: f32) -> Hue {
        Hue {
            alpha: (self.alpha * by).clamp(0., 1.),
            ..self
        }
    }

    /// One colour everywhere: a break's, or the grey of a mark at rest.
    fn plain(&self) -> bool {
        self.calm.is_some() || self.live <= 0.
    }

    fn shown(&self, [r, g, b]: [f32; 3]) -> Hsla {
        let colour = self
            .calm
            .unwrap_or_else(|| rgb((r as u32) << 16 | (g as u32) << 8 | b as u32).into());
        let mut out = motion::lerp_hsla(self.rest, colour, self.live.clamp(0., 1.));
        out.a *= self.alpha;
        out
    }

    /// The colour `share` of the way along the wave.
    pub fn at(&self, share: f32) -> Hsla {
        self.shown(platform::spectrum(share, self.deep))
    }

    /// The colour `turn` of the way round a ring. A `whole` ring gives its
    /// last eighth to the way back to its first colour, so no seam shows
    /// where the end meets the start.
    fn around(&self, turn: f32, whole: bool) -> Hsla {
        const BACK: f32 = 0.88;
        if !whole {
            return self.at(turn);
        }
        if turn <= BACK {
            return self.at(turn / BACK);
        }
        let (last, first) = (
            platform::spectrum(1., self.deep),
            platform::spectrum(0., self.deep),
        );
        self.shown(platform::mix_oklab(
            last,
            first,
            (turn - BACK) / (1. - BACK),
        ))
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

/// The mark: the logo's f alone, with no tile behind it, centred inside a
/// progress rim that fills clockwise as far as `part` goes from the top. The
/// glass is its ground. On the 40 px idle disc the rim sits along the disc's
/// outer edge; on the running pill and the bar it wraps a compact badge.
pub struct Mark {
    pub size: f32,
    pub part: f32,
    pub track: Hsla,
    /// The rim's filled part.
    pub ring: Hue,
    /// The f's wave, which carries the state: the logo's colours, a break's
    /// calm one, or grey while paused.
    pub wave: Hue,
    /// The f's stem.
    pub stem: Hsla,
    /// Draws the perimeter track dashed (used while paused).
    pub dashed: bool,
    /// The side of the f's box, in logical pixels.
    pub glyph: f32,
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
            wave,
            stem,
            dashed,
            glyph,
            rim_inset,
            rim_width,
        } = self;
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let c = bounds.center();
                let r = px((size / 2. - rim_inset).max(1.));
                circle(window, c, r, px(rim_width), track, dashed);
                ring_arc(window, c, r, px(rim_width + 0.2), part, &ring);
                // The f's box starts on a whole device pixel, where its
                // small drawing stands its stem.
                let scale = window.scale_factor();
                let snap = |v: Pixels| px((f32::from(v) * scale).round() / scale);
                let glyph_bounds = Bounds::new(
                    point(snap(c.x - px(glyph / 2.)), snap(c.y - px(glyph / 2.))),
                    gpui::size(px(glyph), px(glyph)),
                );
                paint_glyph(glyph_bounds, stem, wave, window);
            },
        )
        .size(px(size))
        .flex_none()
    }
}

/// Paints the logo's f alone in `bounds`, drawn for that many device
/// pixels: the stem in `stem` and the wave in `wave`'s colours.
pub fn paint_glyph(bounds: Bounds<Pixels>, stem: Hsla, wave: Hue, window: &mut Window) {
    let side = f32::from(bounds.size.width) * window.scale_factor();
    paint_strokes(&platform::Glyph::alone(side), bounds, stem, wave, window);
}

/// Paints the app's tile in `bounds`: the midnight square lit from above
/// with its light edge, the white stem and the wave in the logo's colours.
/// The edge keeps the tile apart from dark chrome as well as light.
pub fn paint_tile_mark(bounds: Bounds<Pixels>, window: &mut Window) {
    // The app's icon as Windows shows it in the taskbar, drawn for exactly
    // this many device pixels and placed on whole ones, so each of its
    // pixels is one of the screen's: no scaling and no path edges.
    let scale = window.scale_factor();
    let n = (f32::from(bounds.size.width) * scale).round().max(1.) as u32;
    let snap = |v: Pixels| px((f32::from(v) * scale).round() / scale);
    let side = px(n as f32 / scale);
    let at = Bounds::new(
        point(snap(bounds.left()), snap(bounds.top())),
        gpui::size(side, side),
    );
    let _ = window.paint_image(at, at, gpui::Corners::default(), tile_image(n), 0, false);
}

thread_local! {
    /// The tile's pictures by their size in device pixels, made once each.
    static TILES: std::cell::RefCell<std::collections::HashMap<u32, std::sync::Arc<gpui::RenderImage>>> =
        std::cell::RefCell::default();
}

/// The app tile `n` device pixels square, as the framework takes a
/// picture: its colours in blue, green, red order.
fn tile_image(n: u32) -> std::sync::Arc<gpui::RenderImage> {
    TILES.with(|tiles| {
        tiles
            .borrow_mut()
            .entry(n)
            .or_insert_with(|| {
                let mut pixels = platform::tile_rgba(false, false, n);
                for pixel in pixels.chunks_exact_mut(4) {
                    pixel.swap(0, 2);
                }
                let image = ::image::RgbaImage::from_raw(n, n, pixels)
                    .unwrap_or_else(|| ::image::RgbaImage::new(n, n));
                std::sync::Arc::new(gpui::RenderImage::new(vec![::image::Frame::new(image)]))
            })
            .clone()
    })
}

/// Fills `glyph`'s stem and wave, scaled from the icon's 64 units to
/// `bounds`. The wave's colours go in four runs, one per pair of the
/// logo's colours, each a left-to-right gradient: four paths a frame rather
/// than one per step, which the title bar paints every frame. The runs
/// share their cut edges exactly, so nothing shows between them and a
/// dimmed wave has no darker seam.
fn paint_strokes(
    glyph: &platform::Glyph,
    bounds: Bounds<Pixels>,
    stem: Hsla,
    wave: Hue,
    window: &mut Window,
) {
    let scale = f32::from(bounds.size.width) / 64.;
    let at =
        |(x, y): (f32, f32)| point(bounds.left() + px(x * scale), bounds.top() + px(y * scale));
    let fill = |outline: &[(f32, f32)], paint: gpui::Background, window: &mut Window| {
        let Some((first, rest)) = outline.split_first() else {
            return;
        };
        let mut path = PathBuilder::fill();
        path.move_to(at(*first));
        for each in rest {
            path.line_to(at(*each));
        }
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, paint);
        }
    };
    if stem.a > 0. {
        for outline in glyph.stem_outlines() {
            fill(&outline, stem.into(), window);
        }
    }
    if wave.alpha <= 0. {
        return;
    }
    if wave.plain() {
        fill(&glyph.wave.whole(), wave.at(0.).into(), window);
        return;
    }
    let last = glyph.wave.len() - 1;
    let cuts = [0.24, 0.46, 0.68].map(|share| glyph.wave.index_at(glyph.place(share)));
    let mut start = 0;
    for run in 0..4 {
        let end = cuts.get(run).copied().unwrap_or(last).min(last);
        if end <= start {
            continue;
        }
        let outline = glyph.wave.outline(start, end);
        let (left, right) = outline
            .iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| {
                (lo.min(p.0), hi.max(p.0))
            });
        fill(
            &outline,
            gpui::linear_gradient(
                90.,
                gpui::linear_color_stop(wave.at(glyph.share(left)), 0.),
                gpui::linear_color_stop(wave.at(glyph.share(right)), 1.),
            ),
            window,
        );
        start = end;
    }
}

/// The rim's filled part in `hue`: one arc where it is one colour, and
/// short arcs end to end, each its own step of the logo's colours, where it
/// is not. A drawing has no gradient that follows a circle.
fn ring_arc(
    window: &mut Window,
    c: gpui::Point<Pixels>,
    r: Pixels,
    width: Pixels,
    part: f32,
    hue: &Hue,
) {
    if part <= 0. || hue.alpha <= 0. {
        return;
    }
    if hue.plain() {
        arc(window, c, r, width, part, hue.at(0.), false);
        return;
    }
    const STEPS: usize = 40;
    let at = |turn: f32| {
        let angle = TAU * turn;
        point(c.x + r * angle.sin(), c.y - r * angle.cos())
    };
    let whole = part >= 1.;
    let part = part.min(1.);
    for step in 0..STEPS {
        let from = step as f32 / STEPS as f32;
        if from >= part {
            break;
        }
        let to = ((step + 1) as f32 / STEPS as f32).min(part);
        let mut path = PathBuilder::stroke(width);
        path.move_to(at(from));
        path.arc_to(point(r, r), px(0.), false, true, at(to));
        if let Ok(path) = path.build() {
            window.paint_path(path, hue.around((from + to) / 2., whole));
        }
    }
}

/// Washes `bounds`, a pill with ends of `radius`, in the logo's colours at
/// `strength`: the time's-up glow. Four gradient runs, cut on whole device
/// pixels so no line shows between them.
pub fn paint_wash(
    bounds: Bounds<Pixels>,
    radius: Pixels,
    strength: f32,
    deep: bool,
    window: &mut Window,
) {
    if strength <= 0. {
        return;
    }
    let scale = window.scale_factor();
    let width = f32::from(bounds.size.width);
    let stops = [0., 0.24, 0.46, 0.68, 1.];
    let colour = |share: f32| -> Hsla {
        let [r, g, b] = platform::spectrum(share, deep);
        let mut colour: Hsla = rgb((r as u32) << 16 | (g as u32) << 8 | b as u32).into();
        colour.a = strength;
        colour
    };
    let edge = |share: f32| bounds.left() + px((width * share * scale).round() / scale);
    for run in 0..4 {
        let (from, to) = (stops[run], stops[run + 1]);
        let part = Bounds::from_corners(
            point(edge(from), bounds.top()),
            point(edge(to), bounds.bottom()),
        );
        let ends = gpui::Corners {
            top_left: if run == 0 { radius } else { px(0.) },
            bottom_left: if run == 0 { radius } else { px(0.) },
            top_right: if run == 3 { radius } else { px(0.) },
            bottom_right: if run == 3 { radius } else { px(0.) },
        };
        window.paint_quad(
            gpui::fill(
                part,
                gpui::linear_gradient(
                    90.,
                    gpui::linear_color_stop(colour(from), 0.),
                    gpui::linear_color_stop(colour(to), 1.),
                ),
            )
            .corner_radii(ends),
        );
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
