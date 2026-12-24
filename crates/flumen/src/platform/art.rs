//! Orbit artwork for Windows icons, the tray, notifications and the companion.
use std::path::{Path, PathBuf};

type Rgb = [f32; 3];
/// Points in the tile's 64-unit box: a line, or a closed outline.
type Points = Vec<(f32, f32)>;

/// The wave's colours on a dark ground, from its left end to its right.
const BRIGHT: [(f32, Rgb); 5] = [
    (0., [255., 196., 83.]),
    (0.24, [251., 129., 137.]),
    (0.46, [191., 124., 255.]),
    (0.68, [99., 127., 250.]),
    (1., [60., 228., 208.]),
];
/// The same colours a step deeper, to hold on a light ground.
const DEEP: [(f32, Rgb); 5] = [
    (0., [242., 160., 28.]),
    (0.24, [238., 92., 108.]),
    (0.46, [162., 87., 245.]),
    (0.68, [72., 103., 240.]),
    (1., [16., 181., 163.]),
];

/// The logo's colours as sRGB, 0 to 255: `u` runs from 0 at the wave's left
/// end to 1 at its right. `deep` is the set for a light ground. Neighbours
/// blend in OKLab, so no step between two of them turns grey.
pub fn spectrum(u: f32, deep: bool) -> Rgb {
    let stops = if deep { &DEEP } else { &BRIGHT };
    let u = u.clamp(0., 1.);
    let j = stops[1..4].iter().take_while(|(t, _)| u > *t).count();
    let (a, c) = stops[j];
    let (b, d) = stops[j + 1];
    mix_oklab(c, d, (u - a) / (b - a))
}

/// `a` to `b` by `t` through OKLab, all as sRGB from 0 to 255.
pub fn mix_oklab(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let (a, b) = (to_oklab(a), to_oklab(b));
    from_oklab(lerp3(a, b, t))
}

fn to_oklab(c: Rgb) -> Rgb {
    let [r, g, b] = lin(c);
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

fn from_oklab([l, a, b]: Rgb) -> Rgb {
    let l_ = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m_ = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s_ = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    [
        srgb(4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_93 * s_),
        srgb(-1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_4 * s_),
        srgb(-0.004_196_086_3 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_),
    ]
}

/// sRGB from 0 to 255 as linear light from 0 to 1, the space every blend
/// here happens in.
fn lin(c: Rgb) -> Rgb {
    c.map(|v| {
        let v = v / 255.;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    })
}

/// One channel of linear light as sRGB from 0 to 255.
fn srgb(v: f32) -> f32 {
    let v = v.clamp(0., 1.);
    255. * if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    }
}

fn lerp3(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// A stroke whose width changes along it, with round ends: its middle line
/// as points in the tile's 64-unit box, and half its width at each.
pub struct Ribbon {
    points: Vec<(f32, f32)>,
    half: Vec<f32>,
    /// The box that holds the whole stroke: left, top, right, bottom.
    reach: [f32; 4],
}

impl Ribbon {
    /// `width` gives the stroke's width at a share of the line's length.
    fn new(points: Vec<(f32, f32)>, width: impl Fn(f32) -> f32) -> Ribbon {
        let mut along = vec![0f32];
        for pair in points.windows(2) {
            let step = (pair[1].0 - pair[0].0).hypot(pair[1].1 - pair[0].1);
            along.push(along[along.len() - 1] + step);
        }
        let whole = along[along.len() - 1].max(1e-6);
        let half: Vec<f32> = along.iter().map(|at| width(at / whole) / 2.).collect();
        let widest = half.iter().copied().fold(0., f32::max);
        let mut reach = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        for &(x, y) in &points {
            reach = [
                reach[0].min(x - widest),
                reach[1].min(y - widest),
                reach[2].max(x + widest),
                reach[3].max(y + widest),
            ];
        }
        Ribbon {
            points,
            half,
            reach,
        }
    }

    /// How far `(px, py)` is outside the stroke: negative inside it. Past
    /// `far` from the stroke's box the answer is only "at least `far`".
    fn distance(&self, px: f32, py: f32, far: f32) -> f32 {
        let [left, top, right, bottom] = self.reach;
        if px < left - far || px > right + far || py < top - far || py > bottom + far {
            return far;
        }
        let mut best = f32::INFINITY;
        for i in 0..self.points.len() - 1 {
            let (a, b) = (self.points[i], self.points[i + 1]);
            let (bax, bay) = (b.0 - a.0, b.1 - a.1);
            let h = (((px - a.0) * bax + (py - a.1) * bay) / (bax * bax + bay * bay).max(1e-9))
                .clamp(0., 1.);
            let d = (px - a.0 - bax * h).hypot(py - a.1 - bay * h);
            best = best.min(d - (self.half[i] + (self.half[i + 1] - self.half[i]) * h));
        }
        best
    }

    /// The direction the line runs at point `i`, as an angle.
    fn heading(&self, i: usize) -> f32 {
        let last = self.points.len() - 1;
        let (a, b) = (
            self.points[i.saturating_sub(1)],
            self.points[(i + 1).min(last)],
        );
        (b.1 - a.1).atan2(b.0 - a.0)
    }

    /// The stroke's two edges, point for point with its middle line: the
    /// one on the line's left hand, then the one on its right.
    fn edges(&self) -> (Points, Points) {
        let mut left = Vec::with_capacity(self.points.len());
        let mut right = Vec::with_capacity(self.points.len());
        for (i, &(x, y)) in self.points.iter().enumerate() {
            let turn = self.heading(i) + std::f32::consts::FRAC_PI_2;
            let (nx, ny) = (turn.cos() * self.half[i], turn.sin() * self.half[i]);
            left.push((x + nx, y + ny));
            right.push((x - nx, y - ny));
        }
        (left, right)
    }

    /// The round end past point `i` of the line, from one edge round to the
    /// other, without the two edge points themselves.
    fn cap(&self, i: usize) -> Vec<(f32, f32)> {
        let (x, y) = self.points[i];
        let from = self.heading(i) + if i == 0 { -1. } else { 1. } * std::f32::consts::FRAC_PI_2;
        (1..8)
            .map(|k| {
                let angle = from - std::f32::consts::PI * k as f32 / 8.;
                (
                    x + angle.cos() * self.half[i],
                    y + angle.sin() * self.half[i],
                )
            })
            .collect()
    }

    /// The stroke from point `from` to point `to` of its line as one closed
    /// outline. An end of the outline that is an end of the line is round,
    /// and one that is not is cut straight across.
    pub fn outline(&self, from: usize, to: usize) -> Vec<(f32, f32)> {
        let (left, right) = self.edges();
        let last = self.points.len() - 1;
        let to = to.min(last);
        let mut out: Vec<(f32, f32)> = left[from..=to].to_vec();
        if to == last {
            out.extend(self.cap(last));
        }
        out.extend(right[from..=to].iter().rev());
        if from == 0 {
            out.extend(self.cap(0));
        }
        out
    }

    /// The whole stroke as one closed outline.
    pub fn whole(&self) -> Vec<(f32, f32)> {
        self.outline(0, self.points.len() - 1)
    }

    /// How many points the middle line has.
    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// The first point of the middle line at or past `x`.
    pub fn index_at(&self, x: f32) -> usize {
        self.points
            .iter()
            .position(|p| p.0 >= x)
            .unwrap_or(self.points.len() - 1)
    }
}

/// A cubic Bézier from `a` through controls `b` and `c` to `d`, as `steps`
/// points after `a`.
fn cubic([a, b, c, d]: [(f32, f32); 4], steps: usize) -> impl Iterator<Item = (f32, f32)> {
    (1..=steps).map(move |k| {
        let t = k as f32 / steps as f32;
        let u = 1. - t;
        let (w0, w1, w2, w3) = (u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t);
        (
            w0 * a.0 + w1 * b.0 + w2 * c.0 + w3 * d.0,
            w0 * a.1 + w1 * b.1 + w2 * c.1 + w3 * d.1,
        )
    })
}

/// One drawing of the f, made for a range of sizes: a small one is not a
/// large one shrunk.
struct Master {
    /// Half the tile's side, in the 64-unit box.
    tile: f32,
    /// The f's size about the box's middle.
    scale: f32,
    /// How far the hook's end drops.
    hook: f32,
    /// The stem stands upright, on whole pixels, where a slant would blur.
    upright: bool,
    /// The stem's width at its ends and at its middle.
    stem: [f32; 2],
    /// The wave's width at its ends and at its middle.
    wave: [f32; 2],
    /// Half the wave's length.
    half: f32,
    /// How far the wave's ends sit below and above the middle.
    rise: f32,
    /// The clear gap the wave cuts through the stem.
    gap: f32,
    /// Glow, highlight and the light along the wave's top: 48 px and up.
    rich: bool,
    /// A quieter edge, where the edge is a large share of the tile.
    soft: bool,
}

impl Master {
    /// The drawing for a tile `px` pixels square, or with `tile` false for
    /// the f alone in a box that size.
    fn of(px: f32, tile: bool) -> Master {
        // One pixel, in units.
        let u = 64. / px.max(1.);
        let plain = Master {
            tile: 0.,
            scale: 1.26,
            hook: 0.2,
            upright: false,
            stem: [6., 7.4],
            wave: [5., 7.4],
            half: 26.,
            rise: 5.4,
            gap: 1.5,
            rich: false,
            soft: false,
        };
        match (tile, px) {
            (false, px) if px <= 20. => Master {
                hook: 2.,
                upright: true,
                stem: [2. * u; 2],
                wave: [2. * u; 2],
                half: 16.,
                rise: u,
                gap: 0.,
                ..plain
            },
            (false, px) if px <= 24. => Master {
                hook: 0.4,
                stem: [6.6, 7.6],
                wave: [6., 7.6],
                rise: 5.,
                gap: 1.3,
                ..plain
            },
            (false, _) => plain,
            (true, px) if px < 22. => Master {
                tile: 32.,
                scale: 1.14,
                hook: 0.8,
                upright: true,
                stem: [2. * u; 2],
                wave: [2. * u; 2],
                half: 24. - u,
                rise: u,
                gap: 0.,
                soft: true,
                ..plain
            },
            (true, px) if px < 28. => Master {
                tile: 31.5,
                scale: 1.1,
                hook: 0.5,
                stem: [6.6, 7.8],
                wave: [6., 7.8],
                half: 23.4,
                rise: 4.8,
                gap: 1.2,
                soft: true,
                ..plain
            },
            (true, px) if px < 48. => Master {
                tile: 30.5,
                scale: 1.04,
                hook: 0.3,
                stem: [6., 7.6],
                wave: [5., 7.6],
                half: 22.4,
                rise: 4.7,
                ..plain
            },
            (true, _) => Master {
                tile: 29.5,
                scale: 0.98,
                hook: 0.,
                stem: [5.2, 7.2],
                wave: [4.2, 7.2],
                half: 21.5,
                rise: 4.6,
                gap: 1.45,
                rich: true,
                ..plain
            },
        }
    }

    /// The stem's middle line, from the hook's end to the tail's. Its lower
    /// half is its upper half turned about the box's middle. `fine` is how
    /// many times the usual number of points it has.
    fn stem_line(&self, fine: usize) -> Vec<(f32, f32)> {
        let a = [(32., 32.), (33., 27.5), (34., 21.5), (35.2, 17.)];
        let b = [
            (35.2, 17.),
            (36.6, 11.6),
            (41.4, 8.),
            (46.2, 12.6 + self.hook),
        ];
        let turned = |p: (f32, f32)| (64. - p.0, 64. - p.1);
        let mut line = vec![b[3]];
        line.extend(cubic([b[3], b[2], b[1], b[0]], 14 * fine));
        line.extend(cubic([a[3], a[2], a[1], a[0]], 14 * fine));
        line.extend(cubic(a.map(turned), 14 * fine));
        line.extend(cubic(b.map(turned), 14 * fine));
        let lean = if self.upright { 0.2133 } else { 0. };
        line.into_iter()
            .map(|(x, y)| {
                (
                    32. + (x - 32. + lean * (y - 32.)) * self.scale,
                    32. + (y - 32.) * self.scale,
                )
            })
            .collect()
    }

    fn wave_line(&self, fine: usize) -> Vec<(f32, f32)> {
        let (h, r) = (self.half, self.rise);
        let ends = [
            (32. - h, 32. + r),
            (32. - h * 0.28, 32. + r),
            (32. + h * 0.28, 32. - r),
            (32. + h, 32. - r),
        ];
        let mut line = vec![ends[0]];
        line.extend(cubic(ends, 28 * fine));
        line
    }
}

/// The logo's f: a stem and the wave that crosses it, as two strokes in the
/// 64-unit box, drawn for one size.
pub struct Glyph {
    pub stem: Ribbon,
    pub wave: Ribbon,
    /// The clear gap the wave cuts through the stem, in units. None when 0.
    pub gap: f32,
    /// Where the wave's colours start and end, in units across the box.
    span: (f32, f32),
}

impl Glyph {
    fn from(master: &Master) -> Glyph {
        Glyph::fine(master, 1)
    }

    /// The f with `fine` times the usual number of points along each stroke,
    /// so a drawing larger than any the app shows has no corners in its
    /// curves.
    fn fine(master: &Master, fine: usize) -> Glyph {
        let [end, middle] = master.stem;
        let stem = Ribbon::new(master.stem_line(fine), |s| {
            end + (middle - end) * (std::f32::consts::PI * s).sin().max(0.).powf(1.1)
        });
        let [end, middle] = master.wave;
        let wave = Ribbon::new(master.wave_line(fine), |s| {
            end + (middle - end) * (std::f32::consts::PI * s).sin().max(0.).powf(0.55)
        });
        Glyph {
            stem,
            wave,
            gap: master.gap,
            span: (32. - master.half - 3., 32. + master.half + 3.),
        }
    }

    /// The f alone, drawn for a box `px` device pixels square.
    pub fn alone(px: f32) -> Glyph {
        Glyph::from(&Master::of(px, false))
    }

    /// The f as it stands on a tile `px` device pixels square.
    #[cfg(test)]
    pub fn on_tile(px: f32) -> Glyph {
        Glyph::from(&Master::of(px, true))
    }

    /// The share of the way along the wave's colours at `x` units.
    pub fn share(&self, x: f32) -> f32 {
        ((x - self.span.0) / (self.span.1 - self.span.0)).clamp(0., 1.)
    }

    /// Where `share` of the way along the wave's colours falls, in units.
    pub fn place(&self, share: f32) -> f32 {
        self.span.0 + (self.span.1 - self.span.0) * share
    }

    /// The stem as closed outlines: one, or two where the wave's gap cuts
    /// it. Each cut runs straight from the gap's crossing of one edge to
    /// its crossing of the other, which follows the wave's own slant.
    pub fn stem_outlines(&self) -> Vec<Vec<(f32, f32)>> {
        if self.gap <= 0. {
            return vec![self.stem.whole()];
        }
        let (left, right) = self.stem.edges();
        let clear = |p: (f32, f32)| self.wave.distance(p.0, p.1, 16.) - self.gap;
        // Where an edge enters the gap and where it leaves it, each as the
        // crossing point and the last or first index clear of the gap.
        let crossings = |edge: &[(f32, f32)]| {
            let inside: Vec<bool> = edge.iter().map(|&p| clear(p) < 0.).collect();
            let first = inside.iter().position(|&i| i)?;
            let last = inside.iter().rposition(|&i| i)?;
            if first == 0 || last + 1 >= edge.len() {
                return None;
            }
            let cross = |a: (f32, f32), b: (f32, f32)| {
                let (da, db) = (clear(a), clear(b));
                let t = (da / (da - db)).clamp(0., 1.);
                (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
            };
            Some((
                first - 1,
                cross(edge[first - 1], edge[first]),
                last + 1,
                cross(edge[last + 1], edge[last]),
            ))
        };
        let (Some(l), Some(r)) = (crossings(&left), crossings(&right)) else {
            return vec![self.stem.whole()];
        };
        let end = self.stem.len() - 1;
        let mut upper: Vec<(f32, f32)> = left[..=l.0].to_vec();
        upper.push(l.1);
        upper.push(r.1);
        upper.extend(right[..=r.0].iter().rev());
        upper.extend(self.stem.cap(0));
        let mut lower = vec![l.3];
        lower.extend(&left[l.2..]);
        lower.extend(self.stem.cap(end));
        lower.extend(right[r.2..].iter().rev());
        lower.push(r.3);
        vec![upper, lower]
    }
}

/// `src` at coverage `src_a` over `dst` at `dst_a`, unpremultiplied, in
/// linear light.
fn over(dst: Rgb, dst_a: f32, src: Rgb, src_a: f32) -> (Rgb, f32) {
    let out_a = src_a + dst_a * (1. - src_a);
    if out_a <= 1e-6 {
        return ([0.; 3], 0.);
    }
    let mix = |d: f32, s: f32| (s * src_a + d * dst_a * (1. - src_a)) / out_a;
    (
        [
            mix(dst[0], src[0]),
            mix(dst[1], src[1]),
            mix(dst[2], src[2]),
        ],
        out_a,
    )
}

/// Coverage of a shape whose signed distance is `d`, softened over `aa`.
fn cover(d: f32, aa: f32) -> f32 {
    (0.5 - d / aa).clamp(0., 1.)
}

/// Distance from `(px, py)` to the segment `a`–`b`.
fn segment(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (bax, bay) = (b.0 - a.0, b.1 - a.1);
    let h = (((px - a.0) * bax + (py - a.1) * bay) / (bax * bax + bay * bay)).clamp(0., 1.);
    (px - a.0 - bax * h).hypot(py - a.1 - bay * h)
}

/// Roughly how far `(px, py)` is outside a squircle centred on the tile,
/// `half` from its middle to an edge: a square whose corners round off
/// without a seam where the curve begins. Negative inside.
fn squircle(px: f32, py: f32, half: f32) -> f32 {
    const N: f32 = 5.;
    let (x, y) = ((px - 32.).abs(), (py - 32.).abs());
    let g = (x.powf(N) + y.powf(N)).powf(1. / N);
    if g < 1e-3 {
        return -half;
    }
    let slope = (x.powf(2. * N - 2.) + y.powf(2. * N - 2.)).sqrt() / g.powf(N - 1.);
    (g - half) / slope.max(1e-3)
}

/// The error function, to about one part in a million.
fn erf(x: f32) -> f32 {
    let t = 1. / (1. + 0.327_591_1 * x.abs());
    let poly = t
        * (0.254_829_6
            + t * (-0.284_496_74 + t * (1.421_413_7 + t * (-1.453_152 + t * 1.061_405_4))));
    (1. - poly * (-x * x).exp()).copysign(x)
}

/// The tile at one size: a midnight squircle lit from its top left, the
/// white stem, and the wave in the logo's colours with its glow beneath.
struct Tile {
    master: Master,
    glyph: Glyph,
    /// The light along the wave's top, on the large drawing.
    shine: Option<Ribbon>,
    /// The edge's width, in units: one pixel, or one and a half from 128.
    edge: f32,
}

const TILE_TOP: Rgb = [39., 50., 111.];
const TILE_BOTTOM: Rgb = [15., 20., 48.];

impl Tile {
    fn new(_dark: bool, _blue: bool, pixels: f32) -> Self {
        let master = Master::of(pixels, true);
        let glyph = Glyph::from(&master);
        let shine = master.rich.then(|| {
            let [end, middle] = master.wave;
            let line = master
                .wave_line(1)
                .into_iter()
                .map(|(x, y)| (x, y - 0.26 * middle))
                .collect();
            Ribbon::new(line, move |s| {
                0.26 * (end + (middle - end) * (std::f32::consts::PI * s).sin().max(0.).powf(0.55))
            })
        });
        let edge = 64. / pixels * if pixels >= 128. { 1.5 } else { 1. };
        Self {
            master,
            glyph,
            shine,
            edge,
        }
    }

    fn at(&self, px: f32, py: f32, aa: f32) -> (Rgb, f32) {
        let half = self.master.tile;
        let outside = squircle(px, py, half);
        let tile = cover(outside, aa);
        if tile <= 0. {
            return ([0.; 3], 0.);
        }
        let down = ((py - (32. - half)) / (2. * half)).clamp(0., 1.);
        let mut rgb = lin(lerp3(TILE_TOP, TILE_BOTTOM, down));
        let paint = |rgb: Rgb, colour: Rgb, a: f32| over(rgb, 1., lin(colour), a).0;
        let wave = self.glyph.wave.distance(px, py, 4.);
        let colour = spectrum(self.glyph.share(px), false);
        if self.master.rich {
            let lit = (1. - (px - 20.).hypot(py - 6.) / 46.).max(0.);
            rgb = paint(rgb, [143., 162., 255.], 0.13 * lit);
            // The wave's glow: the wave blurred by 3 units and set 2 lower.
            let d = self.glyph.wave.distance(px, py - 2., 12.);
            let blur = 3. * std::f32::consts::SQRT_2;
            let glow = 0.5 * (erf(-d / blur) + erf((6. + d) / blur));
            rgb = paint(rgb, colour, 0.13 * glow.clamp(0., 1.));
        }
        let mut stem = cover(self.glyph.stem.distance(px, py, 4.), aa);
        if self.glyph.gap > 0. {
            stem *= 1. - cover(wave - self.glyph.gap, aa);
        }
        rgb = paint(rgb, [255.; 3], stem);
        let on_wave = cover(wave, aa);
        rgb = paint(rgb, colour, on_wave);
        if let Some(shine) = &self.shine {
            let lit = cover(shine.distance(px, py, 4.), aa) * on_wave;
            rgb = paint(rgb, [255.; 3], 0.13 * lit);
        }
        let band = tile * (1. - cover(outside + self.edge, aa));
        let (top, bottom) = if self.master.soft {
            (0.26, 0.12)
        } else {
            (0.36, 0.15)
        };
        rgb = paint(
            rgb,
            lerp3([180., 192., 255.], [143., 158., 234.], down),
            band * (top + (bottom - top) * down),
        );
        (rgb, tile)
    }
}

/// Fills an `n`×`n` RGBA buffer from `at`, which gets a point of a
/// `units`-wide box and the softening width and gives linear light and
/// coverage. Each pixel is the mean of a grid of samples, taken in linear
/// light, so a white edge keeps its weight and colours do not darken where
/// they meet.
fn paint(n: u32, units: f32, at: impl Fn(f32, f32, f32) -> (Rgb, f32)) -> Vec<u8> {
    let grid: u32 = if n >= 128 { 3 } else { 4 };
    let scale = units / n as f32;
    let step = scale / grid as f32;
    let mut rgba = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let (mut sum, mut alpha) = ([0f32; 3], 0f32);
            for sy in 0..grid {
                for sx in 0..grid {
                    let (rgb, a) = at(
                        x as f32 * scale + (sx as f32 + 0.5) * step,
                        y as f32 * scale + (sy as f32 + 0.5) * step,
                        step,
                    );
                    for c in 0..3 {
                        sum[c] += rgb[c] * a;
                    }
                    alpha += a;
                }
            }
            if alpha <= 0. {
                continue;
            }
            let i = ((y * n + x) * 4) as usize;
            let samples = (grid * grid) as f32;
            rgba[i..i + 4].copy_from_slice(&[
                srgb(sum[0] / alpha).round() as u8,
                srgb(sum[1] / alpha).round() as u8,
                srgb(sum[2] / alpha).round() as u8,
                (alpha / samples * 255.).round().clamp(0., 255.) as u8,
            ]);
        }
    }
    rgba
}

/// The midnight tile. Its own edge holds it apart from a dark taskbar.
pub fn tile_rgba(dark: bool, blue: bool, n: u32) -> Vec<u8> {
    let tile = Tile::new(dark, blue, n as f32);
    paint(n, 64., |x, y, aa| tile.at(x, y, aa))
}

/// The f alone, `n`×`n` RGBA, for the tray: no tile, drawn for exactly
/// this size, the stem in `ink` (sRGB, 0 to 255) and the wave in the
/// logo's colours, the deeper set over a light taskbar.
pub fn glyph_rgba(ink: Rgb, deep: bool, n: u32) -> Vec<u8> {
    let glyph = Glyph::alone(n as f32);
    let ink = lin(ink);
    paint(n, 64., |x, y, aa| {
        let wave = glyph.wave.distance(x, y, 4.);
        let mut stem = cover(glyph.stem.distance(x, y, 4.), aa);
        if glyph.gap > 0. {
            stem *= 1. - cover(wave - glyph.gap, aa);
        }
        let colour = lin(spectrum(glyph.share(x), deep));
        over(ink, stem, colour, cover(wave, aa))
    })
}

/// What a notification's picture says happened, as a badge on the tile.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Badge {
    /// No badge: the tile alone.
    None,
    /// A check: a timer interval ended.
    Done,
    /// A bell: a reminder.
    Bell,
}

impl Badge {
    fn key(self) -> &'static str {
        match self {
            Badge::None => "plain",
            Badge::Done => "done",
            Badge::Bell => "bell",
        }
    }
}

/// A notification's picture: the tile in a 76-unit box with room at the
/// lower right for a round badge in the notification's own colours, so it
/// sits on the toast like a sticker. `n`×`n` RGBA.
pub fn logo_rgba(dark: bool, blue: bool, badge: Badge, n: u32) -> Vec<u8> {
    let tile = Tile::new(dark, blue, n as f32 * 64. / 76.);
    // Windows' toast fill and text, light and dark.
    let (fill, ink, edge): (Rgb, Rgb, Rgb) = if dark {
        ([44., 44., 44.], [242., 242., 242.], [80., 80., 84.])
    } else {
        ([249., 249., 249.], [26., 26., 26.], [214., 214., 218.])
    };
    let (fill, ink, edge) = (lin(fill), lin(ink), lin(edge));
    let (cx, cy, r) = (62., 62., 13.5);
    paint(n, 76., |x, y, aa| {
        let (mut rgb, mut a) = tile.at(x, y, aa);
        if badge == Badge::None {
            return (rgb, a);
        }
        let d = (x - cx).hypot(y - cy) - r;
        let ring = cover(d - 1., aa);
        if ring > 0. {
            (rgb, a) = over(rgb, a, edge, ring);
        }
        let disc = cover(d, aa);
        if disc > 0. {
            (rgb, a) = over(rgb, a, fill, disc);
        }
        let mark = match badge {
            Badge::None => 0.,
            Badge::Done => {
                let d = segment(x, y, (56.2, 62.4), (60.2, 66.2)).min(segment(
                    x,
                    y,
                    (60.2, 66.2),
                    (67.6, 57.8),
                ));
                cover(d - 1.35, aa)
            }
            Badge::Bell => {
                let dome = (x - cx).hypot(y - 59.5) - 5.2;
                let qx = (x - cx).abs() - 5.2;
                let qy = (y - 62.8).abs() - 3.3;
                let body = qx.max(0.).hypot(qy.max(0.)) + qx.max(qy).min(0.);
                let rx = (x - cx).abs() - 7.2;
                let ry = (y - 65.6).abs() - 0.9;
                let rim = rx.max(0.).hypot(ry.max(0.)) + rx.max(ry).min(0.) - 0.6;
                let knob = (x - cx).hypot(y - 53.6) - 1.3;
                let clapper = (x - cx).hypot(y - 68.6) - 1.8;
                cover(dome.min(body).min(rim).min(knob).min(clapper), aa)
            }
        };
        if mark > 0. {
            (rgb, a) = over(rgb, a, ink, mark);
        }
        (rgb, a)
    })
}

/// Where the notification pictures live: beside the default data folder,
/// since Windows reads them by path, also after Flumen has quit for a
/// scheduled reminder.
fn folder() -> Option<PathBuf> {
    Some(super::default_data_dir()?.join("toast-art"))
}

/// The bump that renames every file, so Windows' image cache never shows a
/// picture from an older build.
const VERSION: u32 = 5;

fn file(dir: &Path, name: &str, dark: bool, blue: bool) -> PathBuf {
    let theme = if dark { "dark" } else { "light" };
    let accent = if blue { "blue" } else { "red" };
    dir.join(format!("{name}-{theme}-{accent}-v{VERSION}.png"))
}

fn save(path: &Path, n: u32, rgba: Vec<u8>) -> Option<()> {
    if path.exists() {
        return Some(());
    }
    let image = image::RgbaImage::from_raw(n, n, rgba)?;
    image.save(path).ok()
}

/// The header icon for Windows' app id entry, written once: the tile at
/// 96 px. `None` when it could not be written.
pub fn header_icon(dark: bool, blue: bool) -> Option<PathBuf> {
    let dir = folder()?;
    std::fs::create_dir_all(&dir).ok()?;
    let path = file(&dir, "icon", dark, blue);
    save(&path, 96, tile_rgba(dark, blue, 96))?;
    Some(path)
}

/// A notification's picture, written once: 96 px, shown at 48. `None` when
/// it could not be written, and the toast goes without.
pub fn logo(dark: bool, blue: bool, badge: Badge) -> Option<PathBuf> {
    let dir = folder()?;
    std::fs::create_dir_all(&dir).ok()?;
    let path = file(&dir, badge.key(), dark, blue);
    save(&path, 96, logo_rgba(dark, blue, badge, 96))?;
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha_at(rgba: &[u8], n: u32, x: u32, y: u32) -> u8 {
        rgba[((y * n + x) * 4 + 3) as usize]
    }

    #[test]
    fn the_tile_fills_its_middle_and_leaves_its_corners_clear() {
        for (dark, blue) in [(false, false), (true, false), (false, true), (true, true)] {
            let rgba = tile_rgba(dark, blue, 64);
            assert_eq!(rgba.len(), 64 * 64 * 4);
            assert_eq!(alpha_at(&rgba, 64, 32, 32), 255);
            assert_eq!(alpha_at(&rgba, 64, 0, 0), 0);
        }
    }

    #[test]
    fn a_badge_covers_the_lower_right_and_a_plain_logo_leaves_it_clear() {
        for dark in [false, true] {
            // The badge's centre, (62, 62) of 76 units, at 96 px.
            let at = (62. * 96. / 76.) as u32;
            let plain = logo_rgba(dark, false, Badge::None, 96);
            assert_eq!(alpha_at(&plain, 96, at, at), 0);
            for badge in [Badge::Done, Badge::Bell] {
                let rgba = logo_rgba(dark, false, badge, 96);
                assert_eq!(alpha_at(&rgba, 96, at + 12, at), 255, "{badge:?}");
                assert_ne!(rgba, plain);
            }
        }
    }

    #[test]
    fn the_wave_runs_from_amber_to_teal_and_deeper_on_light() {
        let near = |a: Rgb, b: Rgb| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1.5);
        assert!(near(spectrum(0., false), [255., 196., 83.]));
        assert!(near(spectrum(1., false), [60., 228., 208.]));
        assert!(near(spectrum(0.46, false), [191., 124., 255.]));
        assert!(near(spectrum(1., true), [16., 181., 163.]));
    }

    #[test]
    fn the_wave_cuts_a_large_stem_in_two_and_leaves_a_small_one_whole() {
        assert_eq!(Glyph::alone(26.).stem_outlines().len(), 2);
        assert_eq!(Glyph::on_tile(256.).stem_outlines().len(), 2);
        assert_eq!(Glyph::alone(16.).stem_outlines().len(), 1);
        assert_eq!(Glyph::on_tile(16.).stem_outlines().len(), 1);
    }

    #[test]
    fn the_small_f_stands_its_stem_on_whole_pixels() {
        // At 16 and 20 px the stem is the two middle columns, inked all but
        // fully, with all but clear pixels beside them, in a row between
        // the wave and the tail.
        for n in [16u32, 20] {
            let rgba = glyph_rgba([255.; 3], false, n);
            let row = n * 5 / 8;
            assert!(alpha_at(&rgba, n, n / 2 - 1, row) > 235, "{n}");
            assert!(alpha_at(&rgba, n, n / 2, row) > 235, "{n}");
            assert!(alpha_at(&rgba, n, n / 2 - 2, row) < 20, "{n}");
            assert!(alpha_at(&rgba, n, n / 2 + 1, row) < 20, "{n}");
        }
    }

    const APP_ICONS: [(&str, bool, bool); 4] = [
        ("flumen.ico", false, false),
        ("flumen-dark.ico", true, false),
        ("flumen-blue.ico", false, true),
        ("flumen-blue-dark.ico", true, true),
    ];

    #[test]
    fn windows_icons_have_white_or_midnight_tiles_with_clear_corners() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        for (name, dark, _) in APP_ICONS {
            let ico = std::fs::read(assets.join(name)).unwrap();
            let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
            assert_eq!(count, 11);
            for entry in ico[6..].chunks_exact(16).take(count) {
                let offset = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
                let frame = image::load_from_memory(&ico[offset..])
                    .unwrap()
                    .into_rgba8();
                let n = frame.width();
                let background = frame.get_pixel(n / 4, n / 4).0;
                assert_eq!(background[3], 255, "{name} {n}");
                if dark {
                    assert!(background[0] < 100, "{name} {n}");
                } else {
                    assert_eq!(background, [255; 4], "{name} {n}");
                }
                assert!(frame.get_pixel(0, 0)[3] < 32, "{name} {n}");
                assert_ne!(frame.get_pixel(n / 2, n / 2).0, background, "{name} {n}");
            }
        }
    }

    fn app_icon(dark: bool, blue: bool, n: u32) -> Vec<u8> {
        if dark {
            return tile_rgba(true, blue, n);
        }
        paint(n, 64., light_tile(n as f32, 1))
    }

    /// The white tile `px` pixels square, with `fine` as `Glyph::fine` has it.
    fn light_tile(px: f32, fine: usize) -> impl Fn(f32, f32, f32) -> (Rgb, f32) {
        let master = Master::of(px, true);
        let glyph = Glyph::fine(&master, fine);
        let ink = lin([21., 28., 52.]);
        move |x, y, aa| {
            let alpha = cover(squircle(x, y, master.tile), aa);
            let wave = glyph.wave.distance(x, y, 4.);
            let mut stem = cover(glyph.stem.distance(x, y, 4.), aa);
            if glyph.gap > 0. {
                stem *= 1. - cover(wave - glyph.gap, aa);
            }
            let base = over([1.; 3], 1., ink, stem).0;
            let colour = lin(spectrum(glyph.share(x), true));
            (over(base, 1., colour, cover(wave, aa)).0, alpha)
        }
    }

    /// A Mac's icon `n` pixels square: the white tile in Apple's grid, where
    /// it leaves a clear edge all round, on the soft shadow a Mac's icons
    /// stand on. Without that a white tile is lost on a white window.
    fn mac_icon(n: u32) -> Vec<u8> {
        // The tile's own box is seven eighths of the icon.
        let units = 64. * 8. / 7.;
        let edge = (units - 64.) / 2.;
        let px = n as f32 * 7. / 8.;
        let (tile, half) = (light_tile(px, 8), Master::of(px, true).tile);
        paint(n, units, move |x, y, aa| {
            let (x, y) = (x - edge, y - edge);
            let shadow = 0.3 * 0.5 * (1. - erf(squircle(x, y - 0.75, half) / 1.4));
            let (rgb, alpha) = tile(x, y, aa);
            over([0.; 3], shadow, rgb, alpha)
        })
    }

    /// Writes the four app icons in `assets`, each with every size Windows
    /// asks for, as PNG frames. Run it after changing the artwork:
    /// `cargo test -p flumen write_app_icons -- --ignored`.
    #[test]
    #[ignore]
    fn write_app_icons() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        for (name, dark, blue) in APP_ICONS {
            let sizes = [16u32, 20, 24, 32, 40, 48, 64, 72, 96, 128, 256];
            let frames: Vec<Vec<u8>> = sizes
                .iter()
                .map(|&n| {
                    let mut png = Vec::new();
                    image::RgbaImage::from_raw(n, n, app_icon(dark, blue, n))
                        .unwrap()
                        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                        .unwrap();
                    png
                })
                .collect();
            // ICONDIR, then one ICONDIRENTRY per frame, then the PNGs.
            let mut ico = vec![0, 0, 1, 0];
            ico.extend((sizes.len() as u16).to_le_bytes());
            let mut offset = 6 + 16 * sizes.len() as u32;
            for (&n, png) in sizes.iter().zip(&frames) {
                let side = if n >= 256 { 0 } else { n as u8 };
                ico.extend([side, side, 0, 0]);
                ico.extend(1u16.to_le_bytes());
                ico.extend(32u16.to_le_bytes());
                ico.extend((png.len() as u32).to_le_bytes());
                ico.extend(offset.to_le_bytes());
                offset += png.len() as u32;
            }
            for png in &frames {
                ico.extend(png);
            }
            std::fs::write(assets.join(name), ico).unwrap();
            // A preview beside the target folder, to look at the tile.
            let preview = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("..")
                .join("target")
                .join(format!("{name}.png"));
            let _ = std::fs::write(preview, frames.last().unwrap());
        }
        // And the tray's f alone, for a dark and a light taskbar.
        for (ground, ink, deep) in [("dark", [255.; 3], false), ("light", [27., 31., 46.], true)] {
            for n in [16u32, 20, 24, 32] {
                let preview = Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("..")
                    .join("..")
                    .join("target")
                    .join(format!("flumen-tray-{ground}-{n}.png"));
                let _ = image::RgbaImage::from_raw(n, n, glyph_rgba(ink, deep, n))
                    .unwrap()
                    .save(preview);
            }
        }
    }
    /// The drawings in a Mac's icon file: the name macOS knows each by, and
    /// its side in pixels. The old names for the smallest two are left out,
    /// since macOS 27 shows PNGs under them as noise. It takes `ic11` there.
    const MAC_DRAWINGS: [(&[u8; 4], u32); 8] = [
        (b"ic11", 32),
        (b"ic12", 64),
        (b"ic07", 128),
        (b"ic13", 256),
        (b"ic08", 256),
        (b"ic14", 512),
        (b"ic09", 512),
        (b"ic10", 1024),
    ];

    fn mac_icon_file() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installer/mac/Flumen.icns")
    }

    #[test]
    fn the_macs_icon_has_every_size_with_a_white_tile_and_a_clear_edge() {
        let file = std::fs::read(mac_icon_file()).unwrap();
        let number = |at: usize| u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!((&file[..4], number(4)), (&b"icns"[..], file.len()));
        let mut at = 8;
        for (name, side) in MAC_DRAWINGS {
            assert_eq!(&file[at..at + 4], name);
            let next = at + number(at + 4);
            let drawn = image::load_from_memory(&file[at + 8..next])
                .unwrap()
                .into_rgba8();
            assert_eq!(drawn.dimensions(), (side, side));
            assert_eq!(drawn.get_pixel(side / 4, side / 4).0, [255; 4], "{side}");
            assert!(drawn.get_pixel(side / 2, side / 32)[3] < 64, "{side}");
            at = next;
        }
        assert_eq!(at, file.len());
    }

    /// Writes the Mac's icon. Run it after changing the artwork, which takes
    /// about two minutes: `cargo test -p flumen write_mac_icon -- --ignored`.
    #[test]
    #[ignore]
    fn write_mac_icon() {
        let mut drawings = Vec::new();
        for (name, side) in MAC_DRAWINGS {
            let mut png = Vec::new();
            image::RgbaImage::from_raw(side, side, mac_icon(side))
                .unwrap()
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
            drawings.extend(name);
            drawings.extend((png.len() as u32 + 8).to_be_bytes());
            drawings.extend(png);
        }
        let mut file = b"icns".to_vec();
        file.extend((drawings.len() as u32 + 8).to_be_bytes());
        file.extend(drawings);
        std::fs::write(mac_icon_file(), file).unwrap();
    }
}
