use crate::connection::Tint;
use crate::document::Point;
use crate::id::{BlockId, GroupId, SpaceId, StrokeId};
use crate::tag::TagColor;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum InkWidth {
    Fine,
    Medium,
    Bold,
}

impl InkWidth {
    pub const ALL: [InkWidth; 3] = [InkWidth::Fine, InkWidth::Medium, InkWidth::Bold];

    pub fn page_units(self) -> f32 {
        match self {
            InkWidth::Fine => 1.5,
            InkWidth::Medium => 3.0,
            InkWidth::Bold => 6.0,
        }
    }

    /// The width a line or an arrow of this width is drawn at. A thin one is
    /// the width a connection has always had.
    pub fn line_units(self) -> f32 {
        match self {
            InkWidth::Fine => 1.75,
            width => width.page_units(),
        }
    }

    /// The stable name stored in the database.
    pub fn key(self) -> &'static str {
        match self {
            InkWidth::Fine => "fine",
            InkWidth::Medium => "medium",
            InkWidth::Bold => "bold",
        }
    }

    pub fn from_key(key: &str) -> Option<InkWidth> {
        InkWidth::ALL.into_iter().find(|width| width.key() == key)
    }
}

/// `Ink` is the theme's text colour, so default ink reads in light and dark.
/// `Red`, `Blue`, and `Green` are the three ink colours strokes have always
/// had. `Tint` is a colour of the drawing palette, which follows the theme,
/// and `Custom` an exact colour that stays the same in both themes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum InkColor {
    Ink,
    Red,
    Blue,
    Green,
    Tint(Tint),
    Custom([u8; 3]),
}

impl InkColor {
    pub const ALL: [InkColor; 4] = [
        InkColor::Ink,
        InkColor::Red,
        InkColor::Blue,
        InkColor::Green,
    ];

    /// The stable name stored in the database. A custom colour is its hex
    /// code.
    pub fn key(self) -> String {
        match self {
            InkColor::Ink => "ink".into(),
            InkColor::Red => "red".into(),
            InkColor::Blue => "blue".into(),
            InkColor::Green => "green".into(),
            InkColor::Tint(Tint::Text) => "text".into(),
            InkColor::Tint(Tint::Tag(color)) => format!("tag-{}", color.key()),
            // Stored as the custom colour it is, which it reads back as.
            InkColor::Tint(Tint::Hex(rgb)) => hex(rgb),
            InkColor::Custom(rgb) => hex(rgb),
        }
    }

    pub fn from_key(key: &str) -> Option<InkColor> {
        Some(match key {
            "ink" => InkColor::Ink,
            "red" => InkColor::Red,
            "blue" => InkColor::Blue,
            "green" => InkColor::Green,
            "text" => InkColor::Tint(Tint::Text),
            _ => match key.strip_prefix("tag-") {
                Some(tag) => InkColor::Tint(Tint::Tag(TagColor::from_key(tag)?)),
                None => InkColor::Custom(parse_hex(key).filter(|_| key.starts_with('#'))?),
            },
        })
    }
}

/// `#rrggbb`.
pub fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// A colour typed as `#rrggbb` or `rrggbb`, in either case.
pub fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let digits = text.trim();
    let digits = digits.strip_prefix('#').unwrap_or(digits);
    if digits.len() != 6 || !digits.is_ascii() {
        return None;
    }
    let byte = |at: usize| u8::from_str_radix(&digits[at..at + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

/// What drew a stroke. A highlighter's line is wide and see-through.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum PenKind {
    #[default]
    Pen,
    Highlighter,
}

impl PenKind {
    pub fn key(self) -> &'static str {
        match self {
            PenKind::Pen => "pen",
            PenKind::Highlighter => "highlighter",
        }
    }

    pub fn from_key(key: &str) -> Option<PenKind> {
        [PenKind::Pen, PenKind::Highlighter]
            .into_iter()
            .find(|kind| kind.key() == key)
    }

    /// How many times wider than its width setting the line is drawn.
    pub fn spread(self) -> f32 {
        match self {
            PenKind::Pen => 1.,
            PenKind::Highlighter => 2.5,
        }
    }
}

/// The range a stroke's, shape's, or line's opacity stays in, in percent.
pub const OPACITY: std::ops::RangeInclusive<u8> = 10..=100;

/// What a stroke holds beyond its line.
#[derive(Clone, PartialEq, Debug)]
pub struct StrokeLook {
    pub pen: PenKind,
    /// In percent, within `OPACITY`.
    pub opacity: u8,
    /// How wide each point is drawn against the stroke's width, when the
    /// pen varied with speed. Empty otherwise, and always empty or one per
    /// point.
    pub pace: Vec<f32>,
    pub group: Option<GroupId>,
}

impl Default for StrokeLook {
    fn default() -> StrokeLook {
        StrokeLook {
            pen: PenKind::Pen,
            opacity: 100,
            pace: vec![],
            group: None,
        }
    }
}

/// Where a stroke is attached. `at` is a byte offset on a char boundary of
/// the block's text, at most its length. The model moves it with every text
/// edit, so it always names a block that exists. `Margin` is only on Pages
/// and `Canvas` only on a canvas.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum InkAnchor {
    /// Drawn over text: follows one character.
    Text { block: BlockId, at: u32 },
    /// Drawn in a margin or blank space: follows the row that holds `at`,
    /// with x measured from the sheet's text-area left edge.
    Margin { block: BlockId, at: u32 },
    /// Drawn on a canvas away from text: stays at an absolute place, in
    /// canvas units. Text edits never move it.
    Canvas { origin: [f32; 2] },
}

impl InkAnchor {
    /// The text the anchor follows. `None` for a `Canvas` anchor.
    pub fn point(self) -> Option<Point> {
        match self {
            InkAnchor::Text { block, at } | InkAnchor::Margin { block, at } => {
                Some(Point { block, offset: at })
            }
            InkAnchor::Canvas { .. } => None,
        }
    }

    /// The same kind of anchor at another place in the text. A `Canvas`
    /// anchor names no text, so it stays.
    pub(crate) fn moved_to(self, to: Point) -> InkAnchor {
        let (block, at) = (to.block, to.offset);
        match self {
            InkAnchor::Text { .. } => InkAnchor::Text { block, at },
            InkAnchor::Margin { .. } => InkAnchor::Margin { block, at },
            InkAnchor::Canvas { .. } => self,
        }
    }
}

/// One pen stroke. Its points are in page units, relative to the anchor's
/// origin, and never empty or non-finite.
#[derive(Clone, PartialEq, Debug)]
pub struct Stroke {
    id: StrokeId,
    space: SpaceId,
    anchor: InkAnchor,
    width: InkWidth,
    color: InkColor,
    /// Paint order: the creation sequence in its Space.
    seq: u64,
    points: Vec<[f32; 2]>,
    /// Left, top, right, and bottom of `points`, kept with them, so a view
    /// can cull thousands of strokes without reading their points.
    bounds: [f32; 4],
    look: StrokeLook,
    /// Whether it is locked in place.
    locked: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StrokeError {
    NoPoints,
    PointNotFinite,
    OriginNotFinite,
}

impl Stroke {
    /// Rebuilds a stored stroke, checking its points and a canvas origin.
    /// Whether the anchor fits its document is the document's check.
    pub fn from_stored(
        id: StrokeId,
        space: SpaceId,
        anchor: InkAnchor,
        width: InkWidth,
        color: InkColor,
        seq: u64,
        points: Vec<[f32; 2]>,
    ) -> Result<Stroke, StrokeError> {
        check_points(&points)?;
        check_origin(anchor)?;
        Ok(Stroke {
            id,
            space,
            anchor,
            width,
            color,
            seq,
            bounds: bounds(&points),
            points,
            look: StrokeLook::default(),
            locked: false,
        })
    }

    /// The same stroke with what a stored row holds beyond its line. A
    /// `pace` that isn't one finite width per point is dropped, and the
    /// opacity is kept within `OPACITY`.
    pub fn with_look(mut self, look: StrokeLook) -> Stroke {
        self.set_look(look);
        self
    }

    pub(crate) fn set_look(&mut self, mut look: StrokeLook) {
        if look.pace.len() != self.points.len() || look.pace.iter().any(|p| !p.is_finite()) {
            look.pace = vec![];
        }
        look.opacity = look.opacity.clamp(*OPACITY.start(), *OPACITY.end());
        self.look = look;
    }

    pub fn look(&self) -> &StrokeLook {
        &self.look
    }

    pub fn pen(&self) -> PenKind {
        self.look.pen
    }

    pub fn opacity(&self) -> u8 {
        self.look.opacity
    }

    pub fn group(&self) -> Option<GroupId> {
        self.look.group
    }

    /// Whether it is locked, so a drag neither moves it nor picks it.
    pub fn locked(&self) -> bool {
        self.locked
    }

    /// The same stroke locked or not, as a stored row says.
    pub fn with_locked(mut self, locked: bool) -> Stroke {
        self.locked = locked;
        self
    }

    pub(crate) fn set_locked(&mut self, locked: bool) {
        self.locked = locked;
    }

    pub fn id(&self) -> StrokeId {
        self.id
    }

    pub fn space(&self) -> SpaceId {
        self.space
    }

    pub fn anchor(&self) -> InkAnchor {
        self.anchor
    }

    pub fn width(&self) -> InkWidth {
        self.width
    }

    pub fn color(&self) -> InkColor {
        self.color
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    pub fn points(&self) -> &[[f32; 2]] {
        &self.points
    }

    /// The box around the points, relative to the anchor's origin, as left,
    /// top, right, and bottom.
    pub fn bounds(&self) -> [f32; 4] {
        self.bounds
    }

    /// A new stroke. The caller has checked the points.
    pub(crate) fn new(
        space: SpaceId,
        anchor: InkAnchor,
        width: InkWidth,
        color: InkColor,
        seq: u64,
        points: Vec<[f32; 2]>,
    ) -> Stroke {
        Stroke {
            id: StrokeId::generate(),
            space,
            anchor,
            width,
            color,
            seq,
            bounds: bounds(&points),
            points,
            look: StrokeLook::default(),
            locked: false,
        }
    }

    pub(crate) fn set_anchor(&mut self, anchor: InkAnchor) {
        self.anchor = anchor;
    }

    /// Gives the stroke another id, as taking a file's marks does.
    pub(crate) fn set_id(&mut self, id: StrokeId) {
        self.id = id;
    }

    pub(crate) fn set_color(&mut self, color: InkColor) {
        self.color = color;
    }

    pub(crate) fn set_width(&mut self, width: InkWidth) {
        self.width = width;
    }

    pub(crate) fn set_seq(&mut self, seq: u64) {
        self.seq = seq;
    }

    pub(crate) fn set_opacity(&mut self, opacity: u8) {
        self.look.opacity = opacity.clamp(*OPACITY.start(), *OPACITY.end());
    }

    pub(crate) fn set_group(&mut self, group: Option<GroupId>) {
        self.look.group = group;
    }

    /// The same stroke drawn somewhere else. The caller has checked the
    /// points. A speed-varied width follows the points while there are as
    /// many of them.
    pub(crate) fn placed(mut self, anchor: InkAnchor, points: Vec<[f32; 2]>) -> Stroke {
        if self.look.pace.len() != points.len() {
            self.look.pace = vec![];
        }
        Stroke {
            anchor,
            bounds: bounds(&points),
            points,
            ..self
        }
    }

    /// The widths a piece cut out of this stroke keeps: each of its points
    /// takes the width of the nearest place on the stroke, so a cut leaves
    /// the rest of the line looking as it did. Empty for a stroke of one
    /// width.
    pub(crate) fn pace_of(&self, piece: &[[f32; 2]]) -> Vec<f32> {
        if self.look.pace.is_empty() {
            return vec![];
        }
        piece
            .iter()
            .map(|at| nearest_pace(&self.points, &self.look.pace, *at))
            .collect()
    }
}

/// The width at the place on the line `points` nearest `at`.
fn nearest_pace(points: &[[f32; 2]], pace: &[f32], at: [f32; 2]) -> f32 {
    let mut best = (f32::INFINITY, pace[0]);
    for (ix, pair) in points.windows(2).enumerate() {
        let ([ax, ay], [bx, by]) = (pair[0], pair[1]);
        let (dx, dy) = (bx - ax, by - ay);
        let length = dx * dx + dy * dy;
        let t = match length > 0. {
            true => (((at[0] - ax) * dx + (at[1] - ay) * dy) / length).clamp(0., 1.),
            false => 0.,
        };
        let far = (ax + t * dx - at[0]).hypot(ay + t * dy - at[1]);
        if far < best.0 {
            best = (far, pace[ix] + t * (pace[ix + 1] - pace[ix]));
        }
    }
    best.1
}

fn bounds(points: &[[f32; 2]]) -> [f32; 4] {
    points.iter().fold(
        [f32::MAX, f32::MAX, f32::MIN, f32::MIN],
        |[l, t, r, b], [x, y]| [l.min(*x), t.min(*y), r.max(*x), b.max(*y)],
    )
}

/// A `Canvas` anchor's origin must be finite.
pub(crate) fn check_origin(anchor: InkAnchor) -> Result<(), StrokeError> {
    match anchor {
        InkAnchor::Canvas { origin } if !origin.iter().all(|v| v.is_finite()) => {
            Err(StrokeError::OriginNotFinite)
        }
        _ => Ok(()),
    }
}

pub(crate) fn check_points(points: &[[f32; 2]]) -> Result<(), StrokeError> {
    if points.is_empty() {
        return Err(StrokeError::NoPoints);
    }
    if points.iter().flatten().any(|v| !v.is_finite()) {
        return Err(StrokeError::PointNotFinite);
    }
    Ok(())
}

/// A piece of a cut stroke shorter than this is dropped, as too small to
/// see.
const SLIVER: f64 = 0.5;

type P = [f64; 2];

/// What is left of a stroke's centre line `points` after an eraser of
/// `radius` passed along `path`, both relative to the anchor's origin. One
/// point of `path` is a circle. `None` when no part of the line comes
/// within `radius` of the path. Else the parts farther than `radius`, in
/// stroke order, each at least two points and `SLIVER` long, from a cut
/// point through the stroke's own points to a cut point. A stroke of one
/// point is a dot, erased whole.
pub fn cut(points: &[[f32; 2]], path: &[[f32; 2]], radius: f32) -> Option<Vec<Vec<[f32; 2]>>> {
    let wide = |[x, y]: [f32; 2]| [f64::from(x), f64::from(y)];
    let r = f64::from(radius);
    let reach = grow(bounds(points), radius);
    let path: Vec<P> = path.iter().copied().map(wide).collect();
    let eraser: Vec<[P; 2]> = match &path[..] {
        [] => return None,
        [at] => vec![[*at, *at]],
        _ => path.windows(2).map(|w| [w[0], w[1]]).collect(),
    };
    let eraser: Vec<[P; 2]> = eraser
        .into_iter()
        .filter(|[a, b]| {
            meets(
                reach,
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[0].max(b[0]),
                    a[1].max(b[1]),
                ],
            )
        })
        .collect();
    let line: Vec<P> = points.iter().copied().map(wide).collect();
    if let [dot] = line[..] {
        let erased = eraser.iter().any(|s| covered(dot, dot, *s, r).is_some());
        return erased.then(Vec::new);
    }
    // Places along the line as segment index plus the parameter on it.
    let mut erased: Vec<(f64, f64)> = vec![];
    for (i, w) in line.windows(2).enumerate() {
        for s in &eraser {
            if let Some((from, to)) = covered(w[0], w[1], *s, r) {
                erased.push((i as f64 + from, i as f64 + to));
            }
        }
    }
    if erased.is_empty() {
        return None;
    }
    erased.sort_by(|a, b| a.0.total_cmp(&b.0));
    let end = (line.len() - 1) as f64;
    let mut kept = vec![];
    let mut from = 0.;
    for (a, b) in erased {
        if a > from {
            kept.push((from, a));
        }
        from = f64::max(from, b);
    }
    if from < end {
        kept.push((from, end));
    }
    Some(
        kept.into_iter()
            .map(|(a, b)| piece(&line, a, b))
            .filter(|piece| piece.len() >= 2 && length(piece) >= SLIVER)
            .map(|piece| piece.iter().map(|[x, y]| [*x as f32, *y as f32]).collect())
            .collect(),
    )
}

fn grow([l, t, r, b]: [f32; 4], by: f32) -> [f64; 4] {
    [l - by, t - by, r + by, b + by].map(f64::from)
}

fn meets(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// The part of the segment `p`-`q`, as parameters from 0 at `p` to 1 at
/// `q`, within `r` of the segment `a`-`b`, when it has a length. That
/// region is a capsule, which is convex, so the part is one interval: the
/// span of where the line meets the discs at its ends and the band
/// between them.
fn covered(p: P, q: P, [a, b]: [P; 2], r: f64) -> Option<(f64, f64)> {
    let d = [q[0] - p[0], q[1] - p[1]];
    if d == [0., 0.] {
        let e = [b[0] - a[0], b[1] - a[1]];
        let ee = e[0] * e[0] + e[1] * e[1];
        let t = if ee == 0. {
            0.
        } else {
            (((p[0] - a[0]) * e[0] + (p[1] - a[1]) * e[1]) / ee).clamp(0., 1.)
        };
        let (x, y) = (a[0] + t * e[0] - p[0], a[1] + t * e[1] - p[1]);
        return (x * x + y * y <= r * r).then_some((0., 1.));
    }
    let mut spans = vec![in_disc(p, d, a, r)];
    if a != b {
        spans.push(in_disc(p, d, b, r));
        spans.push(in_band(p, d, a, b, r));
    }
    let (lo, hi) = spans
        .into_iter()
        .flatten()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), (x, y)| {
            (lo.min(x), hi.max(y))
        });
    let (lo, hi) = (lo.max(0.), hi.min(1.));
    (lo < hi).then_some((lo, hi))
}

/// Where the line `p + t d` is within `r` of `c`. It goes from the point
/// of the line nearest `c`, not from the quadratic's coefficients, which
/// lose `r` when the segment is long next to it.
fn in_disc(p: P, d: P, c: P, r: f64) -> Option<(f64, f64)> {
    let o = [p[0] - c[0], p[1] - c[1]];
    let dd = d[0] * d[0] + d[1] * d[1];
    let t0 = -(o[0] * d[0] + o[1] * d[1]) / dd;
    let near = [o[0] + t0 * d[0], o[1] + t0 * d[1]];
    let left = r * r - (near[0] * near[0] + near[1] * near[1]);
    (left >= 0.).then(|| {
        let half = (left / dd).sqrt();
        (t0 - half, t0 + half)
    })
}

/// Where the line `p + t d` is within `r` of the segment `a`-`b` and
/// beside it, between the lines square to it at its ends.
fn in_band(p: P, d: P, a: P, b: P, r: f64) -> Option<(f64, f64)> {
    let length = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
    let u = [(b[0] - a[0]) / length, (b[1] - a[1]) / length];
    let n = [-u[1], u[0]];
    let o = [p[0] - a[0], p[1] - a[1]];
    let dot = |v: P, w: P| v[0] * w[0] + v[1] * w[1];
    let along = linear(dot(o, u), dot(d, u), 0., length)?;
    let across = linear(dot(o, n), dot(d, n), -r, r)?;
    let (lo, hi) = (along.0.max(across.0), along.1.min(across.1));
    (lo <= hi).then_some((lo, hi))
}

/// Where `c0 + t c1` lies in `lo..=hi`.
fn linear(c0: f64, c1: f64, lo: f64, hi: f64) -> Option<(f64, f64)> {
    if c1 == 0. {
        return (lo <= c0 && c0 <= hi).then_some((f64::NEG_INFINITY, f64::INFINITY));
    }
    let (x, y) = ((lo - c0) / c1, (hi - c0) / c1);
    Some((x.min(y), x.max(y)))
}

/// The line from place `a` to place `b`, as `cut` numbers places, with
/// the stroke's points strictly between them.
fn piece(line: &[P], a: f64, b: f64) -> Vec<P> {
    let at = |s: f64| {
        let i = (s.floor() as usize).min(line.len() - 2);
        let (p, q) = (line[i], line[i + 1]);
        match s - i as f64 {
            t if t <= 0. => p,
            t if t >= 1. => q,
            t => [p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1])],
        }
    };
    let first = a.floor() as usize + 1;
    let last = b.ceil() as usize;
    std::iter::once(at(a))
        .chain((first..last).map(|k| line[k]))
        .chain(std::iter::once(at(b)))
        .collect()
}

fn length(points: &[P]) -> f64 {
    points
        .windows(2)
        .map(|w| ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_eraser_through_the_middle_of_a_line_leaves_two_pieces_a_radius_either_side() {
        let line = [[0., 0.], [100., 0.]];
        assert_eq!(
            cut(&line, &[[50., -20.], [50., 20.]], 6.),
            Some(vec![vec![[0., 0.], [44., 0.]], vec![[56., 0.], [100., 0.]]])
        );
        assert_eq!(
            cut(
                &line,
                &[[30., -20.], [30., 20.], [70., 20.], [70., -20.]],
                6.
            ),
            Some(vec![
                vec![[0., 0.], [24., 0.]],
                vec![[36., 0.], [64., 0.]],
                vec![[76., 0.], [100., 0.]]
            ]),
            "a path that crosses twice cuts twice"
        );
        assert_eq!(
            cut(&line, &[[50., 3.]], 5.),
            Some(vec![vec![[0., 0.], [46., 0.]], vec![[54., 0.], [100., 0.]]]),
            "a press without moving is a circle, 4 either side at 3 off the line"
        );
    }

    #[test]
    fn an_eraser_over_one_end_leaves_one_piece() {
        assert_eq!(
            cut(&[[0., 0.], [100., 0.]], &[[0., -20.], [0., 20.]], 6.),
            Some(vec![vec![[6., 0.], [100., 0.]]])
        );
    }

    #[test]
    fn an_eraser_along_the_whole_stroke_leaves_nothing_and_a_miss_leaves_it_alone() {
        let line = [[0., 0.], [100., 0.]];
        assert_eq!(cut(&line, &[[-10., 1.], [110., 1.]], 6.), Some(vec![]));
        assert_eq!(cut(&line, &[[50., 7.], [60., 7.]], 6.), None, "7 away");
        assert_eq!(cut(&line, &[[500., 500.]], 6.), None, "far away");
        assert_eq!(cut(&line, &[], 6.), None, "no path");
    }

    #[test]
    fn a_cut_keeps_the_strokes_own_points_and_cuts_across_a_corner() {
        let bent = [[0., 0.], [50., 0.], [50., 50.]];
        assert_eq!(
            cut(&bent, &[[50., 0.]], 6.),
            Some(vec![vec![[0., 0.], [44., 0.]], vec![[50., 6.], [50., 50.]]]),
            "a circle on the corner takes 6 off each side of it"
        );
        let three = [[0., 0.], [50., 0.], [100., 0.]];
        assert_eq!(
            cut(&three, &[[80., -10.], [80., 10.]], 6.),
            Some(vec![
                vec![[0., 0.], [50., 0.], [74., 0.]],
                vec![[86., 0.], [100., 0.]]
            ]),
            "the point at 50 is kept as it was"
        );
    }

    #[test]
    fn a_dot_goes_whole_or_stays() {
        assert_eq!(cut(&[[3., 4.]], &[[0., 0.]], 6.), Some(vec![]), "5 away");
        assert_eq!(
            cut(&[[3., 4.]], &[[10., 4.], [10., 9.]], 6.),
            None,
            "7 away"
        );
    }

    #[test]
    fn a_circle_cuts_a_very_long_line_by_its_radius() {
        assert_eq!(
            cut(&[[-1e9, 0.], [1e9, 0.]], &[[0., 0.]], 6.),
            Some(vec![vec![[-1e9, 0.], [-6., 0.]], vec![[6., 0.], [1e9, 0.]]])
        );
    }

    #[test]
    fn slivers_are_dropped() {
        assert_eq!(
            cut(&[[0., 0.], [100., 0.]], &[[6.25, -20.], [6.25, 20.]], 6.),
            Some(vec![vec![[12.25, 0.], [100., 0.]]]),
            "the quarter unit left of the cut goes"
        );
    }

    #[test]
    fn from_stored_needs_a_finite_canvas_origin() {
        let make = |origin: [f32; 2]| {
            Stroke::from_stored(
                StrokeId::from_bytes(&[1; 16]).unwrap(),
                SpaceId::from_bytes(&[2; 16]).unwrap(),
                InkAnchor::Canvas { origin },
                InkWidth::Fine,
                InkColor::Red,
                0,
                vec![[0.0, 0.0]],
            )
            .map(|stroke| stroke.anchor())
        };
        assert_eq!(
            make([-1e6, 2.5]),
            Ok(InkAnchor::Canvas {
                origin: [-1e6, 2.5]
            })
        );
        assert_eq!(make([f32::NAN, 0.0]), Err(StrokeError::OriginNotFinite));
        assert_eq!(
            make([0.0, f32::INFINITY]),
            Err(StrokeError::OriginNotFinite)
        );
    }

    #[test]
    fn from_stored_needs_finite_points() {
        let make = |points: Vec<[f32; 2]>| {
            Stroke::from_stored(
                StrokeId::from_bytes(&[1; 16]).unwrap(),
                SpaceId::from_bytes(&[2; 16]).unwrap(),
                InkAnchor::Text {
                    block: BlockId::from_bytes(&[3; 16]).unwrap(),
                    at: 0,
                },
                InkWidth::Medium,
                InkColor::Ink,
                0,
                points,
            )
            .map(|stroke| (stroke.points().to_vec(), stroke.bounds()))
        };
        assert_eq!(
            make(vec![[1.5, -2.0]]),
            Ok((vec![[1.5, -2.0]], [1.5, -2.0, 1.5, -2.0])),
            "one point is a dot"
        );
        assert_eq!(
            make(vec![[3.0, 4.0], [-1.0, 9.5], [2.0, -6.0]]),
            Ok((
                vec![[3.0, 4.0], [-1.0, 9.5], [2.0, -6.0]],
                [-1.0, -6.0, 3.0, 9.5]
            )),
            "bounds hold every point"
        );
        assert_eq!(make(vec![]), Err(StrokeError::NoPoints), "no points");
        assert_eq!(
            make(vec![[0.0, 0.0], [f32::NAN, 1.0]]),
            Err(StrokeError::PointNotFinite),
            "a NaN"
        );
        assert_eq!(
            make(vec![[0.0, f32::INFINITY]]),
            Err(StrokeError::PointNotFinite),
            "an infinity"
        );
    }
}
