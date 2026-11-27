//! What a shape or a line looks like as lines on paper: the outline, the
//! hatching, and the solid inside, in page units. The screen and the drawing
//! images of a Markdown export both draw from this, so they show the same
//! wobble. A shape's wobble comes from its id, so it stays the same however
//! often it is drawn.

use flumen_model::{Dash, Fill, Look, Rough, ShapeKind};
use roughr::core::{FillStyle, OpSet, OpSetType, OpType, Options, OptionsBuilder};
use roughr::generator::Generator;

pub type Polyline = Vec<[f32; 2]>;

/// The lines that draw one shape, from the top-left corner of its box.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Sketch {
    pub outline: Vec<Polyline>,
    pub hatch: Vec<Polyline>,
    /// The inside of a solid fill, a closed ring.
    pub solid: Option<Polyline>,
}

/// Straight pieces a curve of the hand-drawn outline is flattened to.
const CURVE_STEPS: usize = 8;
/// The sides of the polygon an ellipse's outline and fill are drawn with.
const ELLIPSE_SIDES: usize = 48;
/// A rounded corner's radius against the shape's shorter side, and at most.
const ROUND_SHARE: f32 = 0.2;
const ROUND_MOST: f32 = 32.;

/// How far the hand-drawn look strays, or `None` for a clean line.
fn roughness(rough: Rough) -> Option<f32> {
    match rough {
        Rough::None => None,
        Rough::Some => Some(1.),
        Rough::Full => Some(2.5),
    }
}

/// A stable number from a shape's or a line's id.
pub fn seed_of(id: [u8; 16]) -> u64 {
    id.iter()
        .fold(0xcbf2_9ce4_8422_2325, |hash: u64, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
        })
        // roughr's generator adds to the seed, so leave it room.
        >> 1
}

fn options(rough: f32, width: f32, seed: u64) -> OptionsBuilder {
    let mut options = OptionsBuilder::default();
    options
        .seed(seed)
        .roughness(rough)
        .stroke_width(width)
        .bowing(1.);
    options
}

/// The polylines an op set draws.
fn polylines(set: &OpSet<f32>) -> Vec<Polyline> {
    let mut lines: Vec<Polyline> = vec![];
    for op in &set.ops {
        match op.op {
            OpType::Move => lines.push(vec![[op.data[0], op.data[1]]]),
            OpType::LineTo => {
                if let Some(line) = lines.last_mut() {
                    line.push([op.data[0], op.data[1]]);
                }
            }
            OpType::BCurveTo => {
                let Some(line) = lines.last_mut() else {
                    continue;
                };
                let Some(&from) = line.last() else {
                    continue;
                };
                let (a, b, to) = (
                    [op.data[0], op.data[1]],
                    [op.data[2], op.data[3]],
                    [op.data[4], op.data[5]],
                );
                for step in 1..=CURVE_STEPS {
                    let t = step as f32 / CURVE_STEPS as f32;
                    let u = 1. - t;
                    let weigh = |k: usize| {
                        u * u * u * from[k]
                            + 3. * u * u * t * a[k]
                            + 3. * u * t * t * b[k]
                            + t * t * t * to[k]
                    };
                    line.push([weigh(0), weigh(1)]);
                }
            }
        }
    }
    lines
}

/// The radius a rounded corner of a shape of `size` has.
fn corner_radius([w, h]: [f32; 2]) -> f32 {
    (w.min(h) * ROUND_SHARE).min(ROUND_MOST)
}

/// The ring around a shape of `size`, as a clean outline.
fn ring(kind: ShapeKind, [w, h]: [f32; 2], round: bool) -> Polyline {
    match kind {
        ShapeKind::Ellipse => (0..ELLIPSE_SIDES)
            .map(|k| {
                let a = std::f32::consts::TAU * k as f32 / ELLIPSE_SIDES as f32;
                [w / 2. * (1. + a.cos()), h / 2. * (1. + a.sin())]
            })
            .collect(),
        ShapeKind::Rectangle | ShapeKind::Frame if round => {
            let r = corner_radius([w, h]);
            let corner = |cx: f32, cy: f32, from: f32| {
                (0..=6).map(move |k| {
                    let a = from + std::f32::consts::FRAC_PI_2 * k as f32 / 6.;
                    [cx + r * a.cos(), cy + r * a.sin()]
                })
            };
            use std::f32::consts::{FRAC_PI_2, PI};
            corner(w - r, r, -FRAC_PI_2)
                .chain(corner(w - r, h - r, 0.))
                .chain(corner(r, h - r, FRAC_PI_2))
                .chain(corner(r, r, PI))
                .collect()
        }
        ShapeKind::Rectangle | ShapeKind::Frame => vec![[0., 0.], [w, 0.], [w, h], [0., h]],
        ShapeKind::Diamond if round => {
            let corners = [[w / 2., 0.], [w, h / 2.], [w / 2., h], [0., h / 2.]];
            let r = corner_radius([w, h]) / (w.hypot(h) / 2.).max(1.);
            let mut out = vec![];
            for k in 0..4 {
                let (a, b, c) = (corners[(k + 3) % 4], corners[k], corners[(k + 1) % 4]);
                let toward = |p: [f32; 2]| [b[0] + (p[0] - b[0]) * r, b[1] + (p[1] - b[1]) * r];
                let (from, to) = (toward(a), toward(c));
                for step in 0..=6 {
                    let t = step as f32 / 6.;
                    let u = 1. - t;
                    out.push([
                        u * u * from[0] + 2. * u * t * b[0] + t * t * to[0],
                        u * u * from[1] + 2. * u * t * b[1] + t * t * to[1],
                    ]);
                }
            }
            out
        }
        ShapeKind::Diamond => vec![[w / 2., 0.], [w, h / 2.], [w / 2., h], [0., h / 2.]],
    }
}

/// The same ring, closed back to its first point.
fn closed(mut ring: Polyline) -> Polyline {
    if let Some(&first) = ring.first() {
        ring.push(first);
    }
    ring
}

/// A rounded rectangle or diamond as an SVG path, which roughr sketches
/// along its curves.
fn rounded_path(kind: ShapeKind, [w, h]: [f32; 2]) -> String {
    let r = corner_radius([w, h]);
    match kind {
        ShapeKind::Diamond => {
            let (mx, my) = (w / 2., h / 2.);
            let cut = (r / mx.hypot(my)).min(0.45);
            let along = |from: [f32; 2], to: [f32; 2]| {
                [
                    from[0] + (to[0] - from[0]) * cut,
                    from[1] + (to[1] - from[1]) * cut,
                ]
            };
            let corners = [[mx, 0.], [w, my], [mx, h], [0., my]];
            let mut d = String::new();
            for k in 0..4 {
                let (a, b, c) = (corners[(k + 3) % 4], corners[k], corners[(k + 1) % 4]);
                let (from, to) = (along(b, a), along(b, c));
                let step = if k == 0 { "M" } else { "L" };
                d.push_str(&format!(
                    "{step} {} {} Q {} {} {} {} ",
                    from[0], from[1], b[0], b[1], to[0], to[1]
                ));
            }
            d.push('Z');
            d
        }
        _ => format!(
            "M {r} 0 L {} 0 Q {w} 0 {w} {r} L {w} {} Q {w} {h} {} {h} L {r} {h} Q 0 {h} 0 {} L 0 {r} Q 0 0 {r} 0 Z",
            w - r,
            h - r,
            w - r,
            h - r
        ),
    }
}

/// What roughr draws for a shape: its outline and, for a hatched fill, its
/// hatching.
fn rough_shape(kind: ShapeKind, size: [f32; 2], look: &Look, rough: f32, seed: u64) -> Sketch {
    let [w, h] = size;
    let width = look.width.page_units();
    let mut built = options(rough, width, seed);
    match look.fill {
        Fill::Hatch | Fill::Cross => {
            built
                .fill(palette::Srgba::new(0., 0., 0., 1.))
                .fill_style(match look.fill {
                    Fill::Cross => FillStyle::CrossHatch,
                    _ => FillStyle::Hachure,
                })
                .fill_weight((width * 0.5).max(0.75))
                .hachure_gap((width * 3.).max(7.))
                .hachure_angle(-41.);
        }
        Fill::None | Fill::Solid => {}
    }
    let built: Options = built.build().expect("every option has a default");
    let options = Some(built);
    let generator = Generator::default();
    let drawn = match (kind, look.round) {
        (ShapeKind::Ellipse, _) => generator.ellipse(w / 2., h / 2., w, h, &options),
        (_, true) => generator.path(rounded_path(kind, size), &options),
        (ShapeKind::Rectangle | ShapeKind::Frame, false) => {
            generator.rectangle(0., 0., w, h, &options)
        }
        (ShapeKind::Diamond, false) => {
            let corners = [[w / 2., 0.], [w, h / 2.], [w / 2., h], [0., h / 2.]]
                .map(|[x, y]| euclid::default::Point2D::new(x, y));
            generator.polygon(&corners, &options)
        }
    };
    let mut sketch = Sketch::default();
    for set in &drawn.sets {
        match set.op_set_type {
            OpSetType::Path => sketch.outline.extend(polylines(set)),
            OpSetType::FillSketch => sketch.hatch.extend(polylines(set)),
            OpSetType::FillPath => {}
        }
    }
    sketch
}

/// The lines a shape of `size` draws at this look, from the top-left corner
/// of its box, turned by `angle` about the box's centre. `plain` leaves out
/// the wobble and the hatching, for a view that shows too much to afford them.
pub fn shape_sketch(
    kind: ShapeKind,
    size: [f32; 2],
    angle: f32,
    look: &Look,
    seed: u64,
    plain: bool,
) -> Sketch {
    let hatched = matches!(look.fill, Fill::Hatch | Fill::Cross);
    let mut sketch = match roughness(look.rough) {
        Some(rough) if !plain => rough_shape(kind, size, look, rough, seed),
        _ if hatched && !plain => {
            let clean = Look {
                dash: Dash::Solid,
                ..*look
            };
            let mut sketch = rough_shape(kind, size, &clean, 0., seed);
            sketch.outline = vec![closed(ring(kind, size, look.round))];
            sketch
        }
        _ => Sketch {
            outline: vec![closed(ring(kind, size, look.round))],
            ..Sketch::default()
        },
    };
    if look.fill == Fill::Solid {
        sketch.solid = Some(ring(kind, size, look.round));
    }
    sketch.outline = dashed(sketch.outline, look.dash, look.width.page_units());
    turned(sketch, size, angle)
}

/// Turns every line of `sketch` about the centre of a box of `size`.
fn turned(mut sketch: Sketch, [w, h]: [f32; 2], angle: f32) -> Sketch {
    if angle == 0. {
        return sketch;
    }
    let (cx, cy) = (w / 2., h / 2.);
    let (sin, cos) = angle.sin_cos();
    let turn = |line: &mut Polyline| {
        for point in line {
            let (x, y) = (point[0] - cx, point[1] - cy);
            *point = [cx + x * cos - y * sin, cy + x * sin + y * cos];
        }
    };
    sketch.outline.iter_mut().for_each(turn);
    sketch.hatch.iter_mut().for_each(turn);
    if let Some(solid) = &mut sketch.solid {
        turn(solid);
    }
    sketch
}

/// The lines a line through `points` draws at this look. `plain` leaves out
/// the wobble.
pub fn line_sketch(points: &[[f32; 2]], look: &Look, seed: u64, plain: bool) -> Vec<Polyline> {
    let width = look.width.line_units();
    let rough = roughness(look.rough).filter(|_| !plain && points.len() >= 2);
    let lines = match rough {
        None => vec![points.to_vec()],
        Some(rough) => {
            let built: Options = options(rough, width, seed)
                .build()
                .expect("every option has a default");
            let options = Some(built);
            let generator = Generator::default();
            let at = |[x, y]: [f32; 2]| euclid::default::Point2D::new(x, y);
            let drawn = match points {
                [from, to] => generator.line(from[0], from[1], to[0], to[1], &options),
                _ if points.len() <= 6 => {
                    let corners: Vec<_> = points.iter().copied().map(at).collect();
                    generator.linear_path(&corners, false, &options)
                }
                _ => {
                    // A sampled curve: a few of its points give roughr a
                    // smooth line to wander along.
                    let step = (points.len() / 6).max(1);
                    let mut knots: Vec<_> = points.iter().step_by(step).copied().map(at).collect();
                    // The last point once: a knot twice over wanders off
                    // twice, which hooks the line's end past its arrowhead.
                    if !(points.len() - 1).is_multiple_of(step) {
                        knots.push(at(points[points.len() - 1]));
                    }
                    generator.curve(&knots, &options)
                }
            };
            drawn
                .sets
                .iter()
                .filter(|set| set.op_set_type == OpSetType::Path)
                .flat_map(polylines)
                .collect()
        }
    };
    dashed(lines, look.dash, width)
}

/// How long a dash and the gap after it are, for a line of `width`.
fn pattern(dash: Dash, width: f32) -> Option<(f32, f32)> {
    match dash {
        Dash::Solid => None,
        Dash::Dashed => Some((width * 4. + 5., width * 3. + 4.)),
        Dash::Dotted => Some((width.min(2.), width * 2.5 + 2.)),
    }
}

/// The most dashes one segment is broken into. A longer segment is drawn
/// solid, so a stored line far beyond the canvas can't stall the frame.
const MAX_DASHES: f32 = 10_000.;

/// Breaks `lines` into dashes.
pub fn dashed(lines: Vec<Polyline>, dash: Dash, width: f32) -> Vec<Polyline> {
    let Some((on, off)) = pattern(dash, width) else {
        return lines;
    };
    // Every step moves on, even for a hairline width.
    let (on, off) = (on.max(0.5), off.max(0.5));
    let mut out = vec![];
    for line in lines {
        let mut drawing = true;
        let mut left = on;
        let mut piece: Polyline = line.first().copied().into_iter().collect();
        for pair in line.windows(2) {
            let (from, to) = (pair[0], pair[1]);
            let length = (to[0] - from[0]).hypot(to[1] - from[1]);
            if !length.is_finite() || length > (on + off) * MAX_DASHES {
                if !drawing {
                    piece = vec![from];
                    drawing = true;
                }
                left = on;
                piece.push(to);
                continue;
            }
            // Walk forward from `from`: subtracting from `length` stops
            // changing it once the segment dwarfs a dash.
            let mut walked = 0.;
            while length - walked > left {
                walked += left;
                let t = walked / length;
                let cut = [
                    from[0] + (to[0] - from[0]) * t,
                    from[1] + (to[1] - from[1]) * t,
                ];
                if drawing {
                    piece.push(cut);
                    out.push(std::mem::take(&mut piece));
                } else {
                    piece = vec![cut];
                }
                drawing = !drawing;
                left = if drawing { on } else { off };
            }
            left -= length - walked;
            if drawing {
                piece.push(to);
            }
        }
        if drawing && piece.len() >= 2 {
            out.push(piece);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use flumen_model::{InkColor, InkWidth};

    fn look(rough: Rough, fill: Fill, dash: Dash) -> Look {
        Look {
            stroke: InkColor::Ink,
            fill,
            fill_color: InkColor::Ink,
            width: InkWidth::Medium,
            dash,
            rough,
            round: false,
            opacity: 100,
            gradient: None,
        }
    }

    fn reach(lines: &[Polyline]) -> [f32; 4] {
        lines.iter().flatten().fold(
            [f32::MAX, f32::MAX, f32::MIN, f32::MIN],
            |[l, t, r, b], [x, y]| [l.min(*x), t.min(*y), r.max(*x), b.max(*y)],
        )
    }

    #[test]
    fn a_line_far_beyond_the_canvas_is_dashed_in_bounded_time() {
        for dash in [Dash::Dashed, Dash::Dotted] {
            let huge = dashed(vec![vec![[0., 0.], [1e10, 0.]]], dash, 3.);
            assert_eq!(huge, vec![vec![[0., 0.], [1e10, 0.]]], "drawn solid");
            let hairline = dashed(vec![vec![[0., 0.], [1000., 0.]]], dash, 0.);
            assert!(!hairline.is_empty() && hairline.len() <= 1000, "{dash:?}");
            let long = dashed(vec![vec![[0., 0.], [1e5, 0.]]], dash, 3.);
            assert!(
                long.len() > 1000,
                "a long line inside the cap is still dashed"
            );
            assert!(long.iter().flatten().all(|[x, _]| (0. ..=1e5).contains(x)));
        }
    }

    #[test]
    fn a_clean_shape_is_exactly_its_box() {
        let sketch = shape_sketch(
            ShapeKind::Rectangle,
            [100., 50.],
            0.,
            &look(Rough::None, Fill::None, Dash::Solid),
            1,
            false,
        );
        assert_eq!(sketch.outline.len(), 1);
        assert_eq!(reach(&sketch.outline), [0., 0., 100., 50.]);
        assert_eq!(
            sketch.outline[0].first(),
            sketch.outline[0].last(),
            "closed"
        );
    }

    #[test]
    fn the_same_seed_draws_the_same_wobble_and_another_seed_another() {
        let draw = |seed| {
            shape_sketch(
                ShapeKind::Rectangle,
                [120., 80.],
                0.,
                &look(Rough::Full, Fill::Hatch, Dash::Solid),
                seed,
                false,
            )
        };
        assert_eq!(draw(7), draw(7));
        assert_ne!(draw(7).outline, draw(8).outline);
        assert!(!draw(7).hatch.is_empty(), "the hatching is drawn");
    }

    #[test]
    fn a_rough_shape_stays_near_its_box() {
        let sketch = shape_sketch(
            ShapeKind::Ellipse,
            [200., 100.],
            0.,
            &look(Rough::Some, Fill::None, Dash::Solid),
            3,
            false,
        );
        let [l, t, r, b] = reach(&sketch.outline);
        assert!(l > -12. && t > -12. && r < 212. && b < 112.);
    }

    #[test]
    fn plain_drawing_has_no_wobble_and_no_hatching() {
        let sketch = shape_sketch(
            ShapeKind::Diamond,
            [40., 40.],
            0.,
            &look(Rough::Full, Fill::Cross, Dash::Solid),
            3,
            true,
        );
        assert!(sketch.hatch.is_empty());
        assert_eq!(reach(&sketch.outline), [0., 0., 40., 40.]);
    }

    #[test]
    fn a_turn_goes_about_the_centre() {
        let sketch = shape_sketch(
            ShapeKind::Rectangle,
            [100., 20.],
            std::f32::consts::FRAC_PI_2,
            &look(Rough::None, Fill::Solid, Dash::Solid),
            1,
            false,
        );
        let [l, t, r, b] = reach(&sketch.outline);
        assert!((l - 40.).abs() < 0.01 && (r - 60.).abs() < 0.01, "{l} {r}");
        assert!((t + 40.).abs() < 0.01 && (b - 60.).abs() < 0.01, "{t} {b}");
        assert!(sketch.solid.is_some(), "the fill turns with it");
    }

    #[test]
    fn dashes_break_a_line_and_keep_to_it() {
        let lines = dashed(vec![vec![[0., 0.], [100., 0.]]], Dash::Dashed, 2.);
        assert!(lines.len() > 3, "{lines:?}");
        assert_eq!(lines[0][0], [0., 0.]);
        assert_eq!(lines[0][1], [13., 0.], "the first dash");
        assert_eq!(lines[1][0], [23., 0.], "after the gap");
        let solid = dashed(vec![vec![[0., 0.], [10., 0.]]], Dash::Solid, 2.);
        assert_eq!(solid, vec![vec![[0., 0.], [10., 0.]]]);
        let dots = dashed(vec![vec![[0., 0.], [40., 0.]]], Dash::Dotted, 2.);
        assert!(dots.iter().all(|dot| (dot[1][0] - dot[0][0]) <= 2.01));
    }

    #[test]
    fn a_line_keeps_its_ends_when_clean_and_stays_close_when_rough() {
        let points = [[0., 0.], [100., 40.]];
        let clean = line_sketch(
            &points,
            &look(Rough::None, Fill::None, Dash::Solid),
            1,
            false,
        );
        assert_eq!(clean, vec![points.to_vec()]);
        let rough = line_sketch(
            &points,
            &look(Rough::Some, Fill::None, Dash::Solid),
            1,
            false,
        );
        let [l, t, r, b] = reach(&rough);
        assert!(
            l > -10. && t > -10. && r < 110. && b < 50.,
            "{l} {t} {r} {b}"
        );
    }
}
