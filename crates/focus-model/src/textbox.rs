use std::ops::RangeInclusive;

use crate::connection::Tint;
use crate::id::{BoxId, GroupId, SpaceId};
use crate::image::ImageWidth;

/// A piece of text on a canvas. Its blocks are one contiguous, non-empty run
/// of its Space's blocks. Its height comes from its text, so it isn't
/// stored. Canvas units are page units.
#[derive(Clone, PartialEq, Debug)]
pub struct TextBox {
    id: BoxId,
    space: SpaceId,
    /// The top-left corner of its first row.
    origin: [f32; 2],
    /// Where its rows wrap.
    width: f32,
    /// Paint order: a newer box paints over an older one.
    seq: u64,
    /// The colour of its border. A box has none until one is picked.
    border: Option<Tint>,
    /// The group it moves and deletes with, if any.
    group: Option<GroupId>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TextBoxError {
    OriginNotFinite,
    WidthNotPositive,
}

impl TextBox {
    pub const NEW_WIDTH: f32 = 320.0;
    /// The range a resize keeps a text box's width in. A box that holds an
    /// image goes down to `ImageWidth::MIN`.
    pub const MIN_WIDTH: f32 = 80.0;
    pub const MAX_WIDTH: f32 = 1600.0;

    /// The widths a box may be resized to, by what it holds. An image box
    /// goes as narrow as an image on Pages.
    pub fn widths(holds_image: bool) -> RangeInclusive<f32> {
        if holds_image {
            f32::from(ImageWidth::MIN)..=f32::from(ImageWidth::MAX)
        } else {
            TextBox::MIN_WIDTH..=TextBox::MAX_WIDTH
        }
    }

    /// Rebuilds a stored box. Its origin must be finite and its width finite
    /// and above zero.
    pub fn from_stored(
        id: BoxId,
        space: SpaceId,
        origin: [f32; 2],
        width: f32,
        seq: u64,
    ) -> Result<TextBox, TextBoxError> {
        if !origin.iter().all(|v| v.is_finite()) {
            return Err(TextBoxError::OriginNotFinite);
        }
        if !(width.is_finite() && width > 0.0) {
            return Err(TextBoxError::WidthNotPositive);
        }
        Ok(TextBox {
            id,
            space,
            origin,
            width,
            seq,
            border: None,
            group: None,
        })
    }

    /// The same box with this border, as it was stored.
    pub fn with_border(self, border: Option<Tint>) -> TextBox {
        TextBox { border, ..self }
    }

    pub fn id(&self) -> BoxId {
        self.id
    }

    pub fn space(&self) -> SpaceId {
        self.space
    }

    pub fn origin(&self) -> [f32; 2] {
        self.origin
    }

    pub fn width(&self) -> f32 {
        self.width
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    pub fn group(&self) -> Option<GroupId> {
        self.group
    }

    /// The same box in `group`, as a stored row names it.
    pub fn with_group(mut self, group: Option<GroupId>) -> TextBox {
        self.group = group;
        self
    }

    pub(crate) fn set_group(&mut self, group: Option<GroupId>) {
        self.group = group;
    }

    /// Gives the box another id, as taking a file's marks does.
    pub(crate) fn set_id(&mut self, id: BoxId) {
        self.id = id;
    }

    pub(crate) fn set_seq(&mut self, seq: u64) {
        self.seq = seq;
    }

    pub fn border(&self) -> Option<Tint> {
        self.border
    }

    /// The caller has checked the origin and that the width is finite and
    /// above zero.
    pub(crate) fn new(space: SpaceId, origin: [f32; 2], width: f32, seq: u64) -> TextBox {
        TextBox {
            id: BoxId::generate(),
            space,
            origin,
            width,
            seq,
            border: None,
            group: None,
        }
    }

    pub(crate) fn set_border(&mut self, border: Option<Tint>) {
        self.border = border;
    }

    /// The caller has checked the origin.
    pub(crate) fn move_to(&mut self, origin: [f32; 2]) {
        self.origin = origin;
    }

    /// Clamped to `range`, which depends on what the box holds. The caller
    /// has checked the width is finite.
    pub(crate) fn resize(&mut self, width: f32, range: RangeInclusive<f32>) {
        self.width = width.clamp(*range.start(), *range.end());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_stored_needs_a_finite_origin_and_a_positive_width() {
        let make = |origin: [f32; 2], width: f32| {
            TextBox::from_stored(
                BoxId::from_bytes(&[1; 16]).unwrap(),
                SpaceId::from_bytes(&[2; 16]).unwrap(),
                origin,
                width,
                3,
            )
            .map(|b| (b.origin(), b.width(), b.seq()))
        };
        assert_eq!(
            make([-12.5, 4.0], 0.5),
            Ok(([-12.5, 4.0], 0.5, 3)),
            "any positive width loads"
        );
        assert_eq!(
            make([f32::NAN, 0.0], 320.0),
            Err(TextBoxError::OriginNotFinite)
        );
        assert_eq!(
            make([0.0, f32::NEG_INFINITY], 320.0),
            Err(TextBoxError::OriginNotFinite)
        );
        assert_eq!(make([0.0, 0.0], 0.0), Err(TextBoxError::WidthNotPositive));
        assert_eq!(
            make([0.0, 0.0], f32::INFINITY),
            Err(TextBoxError::WidthNotPositive)
        );
    }
}
