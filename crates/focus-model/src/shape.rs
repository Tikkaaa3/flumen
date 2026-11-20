//! A shape a person draws: a rectangle, a diamond, or an ellipse, with the
//! look the settings panel gives it. A line or an arrow is a `Connection`,
//! which shares this look.

use crate::id::{GroupId, ShapeId, SpaceId};
use crate::ink::{InkAnchor, InkColor, InkWidth, OPACITY, check_origin};

/// Stands for a set of objects moved, aligned, and deleted together. It has
/// no row of its own: every member's row names the group.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Group;

/// The smallest a shape may be on either side, in page units.
pub const MIN_SHAPE: f32 = 1.;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ShapeKind {
    Rectangle,
    Diamond,
    Ellipse,
}

impl ShapeKind {
    pub const ALL: [ShapeKind; 3] = [ShapeKind::Rectangle, ShapeKind::Diamond, ShapeKind::Ellipse];

    pub fn key(self) -> &'static str {
        match self {
            ShapeKind::Rectangle => "rectangle",
            ShapeKind::Diamond => "diamond",
            ShapeKind::Ellipse => "ellipse",
        }
    }

    pub fn from_key(key: &str) -> Option<ShapeKind> {
        ShapeKind::ALL.into_iter().find(|kind| kind.key() == key)
    }
}

/// How a shape's inside is painted.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Fill {
    None,
    Hatch,
    Cross,
    Solid,
}

impl Fill {
    pub const ALL: [Fill; 4] = [Fill::None, Fill::Hatch, Fill::Cross, Fill::Solid];

    pub fn key(self) -> &'static str {
        match self {
            Fill::None => "none",
            Fill::Hatch => "hatch",
            Fill::Cross => "cross",
            Fill::Solid => "solid",
        }
    }

    pub fn from_key(key: &str) -> Option<Fill> {
        Fill::ALL.into_iter().find(|fill| fill.key() == key)
    }
}

/// How a line is broken up along its length.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Dash {
    Solid,
    Dashed,
    Dotted,
}

impl Dash {
    pub const ALL: [Dash; 3] = [Dash::Solid, Dash::Dashed, Dash::Dotted];

    pub fn key(self) -> &'static str {
        match self {
            Dash::Solid => "solid",
            Dash::Dashed => "dashed",
            Dash::Dotted => "dotted",
        }
    }

    pub fn from_key(key: &str) -> Option<Dash> {
        Dash::ALL.into_iter().find(|dash| dash.key() == key)
    }
}

/// How hand-drawn a line looks.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Rough {
    None,
    Some,
    Full,
}

impl Rough {
    pub const ALL: [Rough; 3] = [Rough::None, Rough::Some, Rough::Full];

    pub fn key(self) -> &'static str {
        match self {
            Rough::None => "none",
            Rough::Some => "some",
            Rough::Full => "full",
        }
    }

    pub fn from_key(key: &str) -> Option<Rough> {
        Rough::ALL.into_iter().find(|rough| rough.key() == key)
    }
}

/// What the settings panel sets on a shape or a line. A line has no fill and
/// no corners, and keeps them for when its style is pasted onto a shape.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Look {
    pub stroke: InkColor,
    pub fill: Fill,
    pub fill_color: InkColor,
    pub width: InkWidth,
    pub dash: Dash,
    pub rough: Rough,
    pub round: bool,
    /// In percent, within `OPACITY`.
    pub opacity: u8,
}

impl Default for Look {
    /// A new shape's look: slightly hand-drawn, in the text's colour, with
    /// no fill.
    fn default() -> Look {
        Look {
            stroke: InkColor::Ink,
            fill: Fill::None,
            fill_color: InkColor::Ink,
            width: InkWidth::Medium,
            dash: Dash::Solid,
            rough: Rough::Some,
            round: false,
            opacity: 100,
        }
    }
}

impl Look {
    /// The look a line between two boxes has always had: thin, smooth, and
    /// solid.
    pub fn plain_line(stroke: InkColor) -> Look {
        Look {
            stroke,
            width: InkWidth::Fine,
            rough: Rough::None,
            ..Look::default()
        }
    }

    /// The same look with its opacity within `OPACITY`.
    pub fn clamped(self) -> Look {
        Look {
            opacity: self.opacity.clamp(*OPACITY.start(), *OPACITY.end()),
            ..self
        }
    }
}

/// A shape on a note. `at` is the top-left corner of its box before it is
/// turned, in page units from its anchor's origin, and `angle` turns it
/// about the box's centre, in radians.
#[derive(Clone, PartialEq, Debug)]
pub struct Shape {
    id: ShapeId,
    space: SpaceId,
    kind: ShapeKind,
    anchor: InkAnchor,
    at: [f32; 2],
    size: [f32; 2],
    angle: f32,
    look: Look,
    /// Paint order, shared with the strokes and lines of its Space.
    seq: u64,
    group: Option<GroupId>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShapeError {
    NotFinite,
    TooSmall,
    TooFar,
}

/// How far from the origin, in page units, a shape's corner, size, or a
/// free line end may reach. Far past the canvas edge, it bounds the work
/// drawing a stored row can ask for.
pub const MAX_REACH: f32 = 1e7;

/// Whether every value is finite and within `MAX_REACH`.
pub(crate) fn within_reach(values: &[f32]) -> bool {
    values.iter().all(|v| v.is_finite() && v.abs() <= MAX_REACH)
}

/// A place and size a shape may have: finite, within `MAX_REACH`, and no
/// side under `MIN_SHAPE`.
pub(crate) fn check_box(
    anchor: InkAnchor,
    at: [f32; 2],
    size: [f32; 2],
    angle: f32,
) -> Result<(), ShapeError> {
    let finite = at.iter().chain(&size).all(|v| v.is_finite()) && angle.is_finite();
    if !finite || check_origin(anchor).is_err() {
        return Err(ShapeError::NotFinite);
    }
    let origin = match anchor {
        InkAnchor::Canvas { origin } => origin,
        _ => [0., 0.],
    };
    if !within_reach(&[at[0], at[1], size[0], size[1], origin[0], origin[1]]) {
        return Err(ShapeError::TooFar);
    }
    if size.iter().any(|side| *side < MIN_SHAPE) {
        return Err(ShapeError::TooSmall);
    }
    Ok(())
}

impl Shape {
    /// Rebuilds a stored shape. Whether its anchor fits its document is the
    /// document's check.
    #[expect(clippy::too_many_arguments, reason = "one argument per stored column")]
    pub fn from_stored(
        id: ShapeId,
        space: SpaceId,
        kind: ShapeKind,
        anchor: InkAnchor,
        at: [f32; 2],
        size: [f32; 2],
        angle: f32,
        look: Look,
        seq: u64,
        group: Option<GroupId>,
    ) -> Result<Shape, ShapeError> {
        check_box(anchor, at, size, angle)?;
        Ok(Shape {
            id,
            space,
            kind,
            anchor,
            at,
            size,
            angle,
            look: look.clamped(),
            seq,
            group,
        })
    }

    /// A new shape. The caller has checked its place and size.
    #[expect(clippy::too_many_arguments, reason = "one argument per part of it")]
    pub(crate) fn new(
        space: SpaceId,
        kind: ShapeKind,
        anchor: InkAnchor,
        at: [f32; 2],
        size: [f32; 2],
        angle: f32,
        look: Look,
        seq: u64,
    ) -> Shape {
        Shape {
            id: ShapeId::generate(),
            space,
            kind,
            anchor,
            at,
            size,
            angle,
            look: look.clamped(),
            seq,
            group: None,
        }
    }

    pub fn id(&self) -> ShapeId {
        self.id
    }

    pub fn space(&self) -> SpaceId {
        self.space
    }

    pub fn kind(&self) -> ShapeKind {
        self.kind
    }

    pub fn anchor(&self) -> InkAnchor {
        self.anchor
    }

    pub fn at(&self) -> [f32; 2] {
        self.at
    }

    pub fn size(&self) -> [f32; 2] {
        self.size
    }

    pub fn angle(&self) -> f32 {
        self.angle
    }

    pub fn look(&self) -> Look {
        self.look
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    pub fn group(&self) -> Option<GroupId> {
        self.group
    }

    pub(crate) fn set_anchor(&mut self, anchor: InkAnchor) {
        self.anchor = anchor;
    }

    pub(crate) fn set_look(&mut self, look: Look) {
        self.look = look.clamped();
    }

    pub(crate) fn set_seq(&mut self, seq: u64) {
        self.seq = seq;
    }

    pub(crate) fn set_group(&mut self, group: Option<GroupId>) {
        self.group = group;
    }

    /// Gives the shape another id, as taking a file's marks does.
    pub(crate) fn set_id(&mut self, id: ShapeId) {
        self.id = id;
    }

    /// Gives the shape a new place. The caller has checked it.
    pub(crate) fn place(&mut self, anchor: InkAnchor, at: [f32; 2], size: [f32; 2], angle: f32) {
        self.anchor = anchor;
        self.at = at;
        self.size = size;
        self.angle = angle;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make(size: [f32; 2], angle: f32) -> Result<Shape, ShapeError> {
        Shape::from_stored(
            ShapeId::from_bytes(&[1; 16]).unwrap(),
            SpaceId::from_bytes(&[2; 16]).unwrap(),
            ShapeKind::Ellipse,
            InkAnchor::Canvas { origin: [0., 0.] },
            [5., 6.],
            size,
            angle,
            Look::default(),
            3,
            None,
        )
    }

    #[test]
    fn a_stored_shape_needs_finite_numbers_and_some_size() {
        assert!(make([10., 20.], 0.5).is_ok());
        assert_eq!(make([0.5, 20.], 0.).unwrap_err(), ShapeError::TooSmall);
        assert_eq!(
            make([f32::NAN, 20.], 0.).unwrap_err(),
            ShapeError::NotFinite
        );
        assert_eq!(
            make([10., 20.], f32::INFINITY).unwrap_err(),
            ShapeError::NotFinite
        );
        assert_eq!(make([1e10, 20.], 0.).unwrap_err(), ShapeError::TooFar);
        assert!(make([MAX_REACH, 20.], 0.).is_ok());
    }

    #[test]
    fn keys_round_trip() {
        for kind in ShapeKind::ALL {
            assert_eq!(ShapeKind::from_key(kind.key()), Some(kind));
        }
        for fill in Fill::ALL {
            assert_eq!(Fill::from_key(fill.key()), Some(fill));
        }
        for dash in Dash::ALL {
            assert_eq!(Dash::from_key(dash.key()), Some(dash));
        }
        for rough in Rough::ALL {
            assert_eq!(Rough::from_key(rough.key()), Some(rough));
        }
    }

    #[test]
    fn opacity_stays_in_its_range() {
        let look = Look {
            opacity: 0,
            ..Look::default()
        };
        assert_eq!(look.clamped().opacity, 10);
    }
}
