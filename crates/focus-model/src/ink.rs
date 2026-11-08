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
/// edit, so it always names a block that exists.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum InkAnchor {
    /// Drawn over text: follows one character.
    Text { block: BlockId, at: u32 },
    /// Drawn in a margin or blank space: follows the row that holds `at`,
    /// with x measured from the sheet's text-area left edge.
    Margin { block: BlockId, at: u32 },
}

impl InkAnchor {
    pub fn point(self) -> Point {
        match self {
            InkAnchor::Text { block, at } | InkAnchor::Margin { block, at } => {
                Point { block, offset: at }
            }
        }
    }

    /// The same kind of anchor at another place.
    pub(crate) fn moved_to(self, to: Point) -> InkAnchor {
        let (block, at) = (to.block, to.offset);
        match self {
            InkAnchor::Text { .. } => InkAnchor::Text { block, at },
            InkAnchor::Margin { .. } => InkAnchor::Margin { block, at },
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
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StrokeError {
    NoPoints,
    PointNotFinite,
}

impl Stroke {
    /// Rebuilds a stored stroke, checking its points. Whether the anchor
    /// fits its block is `Document::from_stored`'s check.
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
        Ok(Stroke {
            id,
            space,
            anchor,
            width,
            color,
            seq,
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
            points,
            ..self
        }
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
            .map(|stroke| stroke.points().to_vec())
        };
        assert_eq!(
            make(vec![[1.5, -2.0]]),
            Ok(vec![[1.5, -2.0]]),
            "one point is a dot"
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
