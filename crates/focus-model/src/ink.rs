use crate::document::Point;
use crate::id::{BlockId, SpaceId, StrokeId};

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
}

/// `Ink` is the theme's text colour, so default ink reads in light and dark.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum InkColor {
    Ink,
    Red,
    Blue,
    Green,
}

impl InkColor {
    pub const ALL: [InkColor; 4] = [
        InkColor::Ink,
        InkColor::Red,
        InkColor::Blue,
        InkColor::Green,
    ];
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
        })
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
        }
    }

    pub(crate) fn set_anchor(&mut self, anchor: InkAnchor) {
        self.anchor = anchor;
    }

    /// The same stroke drawn somewhere else. The caller has checked the
    /// points.
    pub(crate) fn placed(self, anchor: InkAnchor, points: Vec<[f32; 2]>) -> Stroke {
        Stroke {
            anchor,
            bounds: bounds(&points),
            points,
            ..self
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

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
