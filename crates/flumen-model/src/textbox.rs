use std::ops::RangeInclusive;

use crate::connection::Tint;
use crate::id::{BoxId, GroupId, SpaceId};
use crate::image::ImageWidth;
use crate::shape::GradientDir;

/// What paints under a box's text: a palette colour, which may run into a
/// second one.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct BoxFill {
    pub color: Tint,
    pub gradient: Option<(Tint, GradientDir)>,
}

impl BoxFill {
    pub fn solid(color: Tint) -> BoxFill {
        BoxFill {
            color,
            gradient: None,
        }
    }
}

/// One setting of a box's background, which the settings panel changes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BoxFillChange {
    /// The colour, or none, which takes the gradient with it.
    Color(Option<Tint>),
    /// Which way the gradient runs, or none for one colour. A box with no
    /// background keeps none.
    Gradient(Option<GradientDir>),
    /// The gradient's second colour. A box with one colour runs down into
    /// it.
    To(Tint),
}

impl BoxFillChange {
    /// What `fill` becomes with this change.
    pub fn applied(self, fill: Option<BoxFill>) -> Option<BoxFill> {
        match self {
            BoxFillChange::Color(None) => None,
            BoxFillChange::Color(Some(color)) => Some(BoxFill {
                color,
                gradient: fill.and_then(|fill| fill.gradient),
            }),
            BoxFillChange::Gradient(dir) => fill.map(|fill| BoxFill {
                gradient: dir.map(|dir| {
                    let to = fill
                        .gradient
                        .map_or_else(|| second_tint(fill.color), |(to, _)| to);
                    (to, dir)
                }),
                ..fill
            }),
            BoxFillChange::To(to) => fill.map(|fill| BoxFill {
                gradient: Some((to, fill.gradient.map_or(GradientDir::Down, |(_, dir)| dir))),
                ..fill
            }),
        }
    }
}

/// How big a box's text is, against the size Pages show text at. Every
/// kind of block in the box grows or shrinks by the same factor.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum TextSize {
    Small,
    #[default]
    Medium,
    Large,
    Huge,
}

impl TextSize {
    /// Every size, smallest first, as the settings panel shows them.
    pub const ALL: [TextSize; 4] = [
        TextSize::Small,
        TextSize::Medium,
        TextSize::Large,
        TextSize::Huge,
    ];

    /// What the size multiplies the text's own sizes by.
    pub fn scale(self) -> f32 {
        match self {
            TextSize::Small => 0.75,
            TextSize::Medium => 1.,
            TextSize::Large => 1.5,
            TextSize::Huge => 2.25,
        }
    }

    /// The stable name stored in the database.
    pub fn key(self) -> &'static str {
        match self {
            TextSize::Small => "s",
            TextSize::Medium => "m",
            TextSize::Large => "l",
            TextSize::Huge => "xl",
        }
    }

    pub fn from_key(key: &str) -> Option<TextSize> {
        TextSize::ALL.into_iter().find(|size| size.key() == key)
    }
}

/// Where a box's rows sit across its width.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum TextAlign {
    #[default]
    Left,
    Centre,
    Right,
}

impl TextAlign {
    pub const ALL: [TextAlign; 3] = [TextAlign::Left, TextAlign::Centre, TextAlign::Right];

    /// The share of a row's spare room that goes to its left.
    pub fn share(self) -> f32 {
        match self {
            TextAlign::Left => 0.,
            TextAlign::Centre => 0.5,
            TextAlign::Right => 1.,
        }
    }

    /// The stable name stored in the database.
    pub fn key(self) -> &'static str {
        match self {
            TextAlign::Left => "left",
            TextAlign::Centre => "centre",
            TextAlign::Right => "right",
        }
    }

    pub fn from_key(key: &str) -> Option<TextAlign> {
        TextAlign::ALL.into_iter().find(|align| align.key() == key)
    }
}

/// What frames a box. A card pads its text and paints a rounded panel with
/// a border around it; plain is the look boxes had before cards. A box that
/// holds only a flashcard, only code, or only an image, and a box on a PDF,
/// paints plain whatever this says.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum BoxFrame {
    #[default]
    Card,
    Plain,
}

impl BoxFrame {
    pub const ALL: [BoxFrame; 2] = [BoxFrame::Card, BoxFrame::Plain];

    /// The stable name stored in the database.
    pub fn key(self) -> &'static str {
        match self {
            BoxFrame::Card => "card",
            BoxFrame::Plain => "plain",
        }
    }

    pub fn from_key(key: &str) -> Option<BoxFrame> {
        BoxFrame::ALL.into_iter().find(|frame| frame.key() == key)
    }

    /// The frame a box set to this paints, holding `holds`, on a PDF or
    /// not. A flashcard, code, or an image alone in a box has a frame of
    /// its own, and a box on a PDF sits on the page's own paper, so each
    /// paints plain.
    pub fn painted(self, holds: BoxHolds, pdf: bool) -> BoxFrame {
        if pdf || holds != BoxHolds::Text {
            BoxFrame::Plain
        } else {
            self
        }
    }
}

/// What a box holds, as far as its frame goes: text, or one flashcard, one
/// code block, or an image, alone.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum BoxHolds {
    Text,
    Card,
    Code,
    Image,
}

/// How far a card's frame reaches past its text at each side, and above
/// and below, in canvas units.
pub const CARD_PAD: [f32; 2] = [16., 20.];
/// How far a plain box's thin outline sits past its text on every side.
pub const PLAIN_PAD: f32 = 4.;

/// How far a box's painted frame reaches past its text, `[at each side,
/// above and below]`, in canvas units: what a person sees and touches as
/// the box. `frame` is what the box is set to. A card pads its text; a
/// plain box keeps the thin outline boxes always had, and a lone flashcard
/// or image none, since it is the box. Every count of a box's size, in the
/// editor and the tools alike, goes through here.
pub fn box_pad(frame: BoxFrame, holds: BoxHolds, pdf: bool) -> [f32; 2] {
    match (frame.painted(holds, pdf), holds) {
        (_, BoxHolds::Card | BoxHolds::Image) => [0., 0.],
        (BoxFrame::Card, _) => CARD_PAD,
        (BoxFrame::Plain, _) => [PLAIN_PAD, PLAIN_PAD],
    }
}

/// How a box's text looks: its colour, its size, and where its rows sit.
/// A new box has the text's own colour at Pages' size, on the left.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct BoxText {
    pub color: Tint,
    pub size: TextSize,
    pub align: TextAlign,
}

impl Default for BoxText {
    fn default() -> BoxText {
        BoxText {
            color: Tint::Text,
            size: TextSize::Medium,
            align: TextAlign::Left,
        }
    }
}

/// One setting of the look of a box, which the settings panel changes for
/// every picked box at once.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BoxLookChange {
    TextColor(Tint),
    TextSize(TextSize),
    TextAlign(TextAlign),
    /// The border's colour, or none.
    Border(Option<Tint>),
    /// Its frame: a card or plain.
    Frame(BoxFrame),
}

impl BoxLookChange {
    /// What `text` becomes with this change. A border or a frame leaves it
    /// as it is.
    pub fn applied(self, text: BoxText) -> BoxText {
        match self {
            BoxLookChange::TextColor(color) => BoxText { color, ..text },
            BoxLookChange::TextSize(size) => BoxText { size, ..text },
            BoxLookChange::TextAlign(align) => BoxText { align, ..text },
            BoxLookChange::Border(_) | BoxLookChange::Frame(_) => text,
        }
    }
}

/// The second colour a new gradient from `from` takes, as a shape's does.
fn second_tint(from: Tint) -> Tint {
    match crate::shape::second_color(crate::ink::InkColor::Tint(from)) {
        crate::ink::InkColor::Tint(tint) => tint,
        _ => Tint::Text,
    }
}

/// A piece of text on a canvas. Its blocks are one contiguous, non-empty run
/// of its Space's blocks. Its height comes from its text, or from the least
/// height it keeps when that is taller. Canvas units are page units.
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
    /// What paints under its text. A box has none until one is picked.
    fill: Option<BoxFill>,
    /// Its text's colour, size, and alignment.
    text: BoxText,
    /// The group it moves and deletes with, if any.
    group: Option<GroupId>,
    /// Whether it is locked in place.
    locked: bool,
    /// What frames it: a card unless someone picked plain.
    frame: BoxFrame,
    /// The least height its text's rectangle keeps, in canvas units as
    /// `width` is, or none when its text alone sets its height. Its text can
    /// still make it taller. The frame pads it as it pads the text.
    min_height: Option<f32>,
    // None preserves content-based fitting on previously saved boxes.
    fixed_width: Option<bool>,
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
    /// The tallest least height a box keeps.
    pub const MAX_HEIGHT: f32 = 4000.0;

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
            fill: None,
            text: BoxText::default(),
            group: None,
            locked: false,
            frame: BoxFrame::Card,
            min_height: None,
            fixed_width: None,
        })
    }

    /// The same box with this least height, as it was stored. A height that
    /// isn't finite and above zero is none, and one past `MAX_HEIGHT` is
    /// `MAX_HEIGHT`.
    pub fn with_min_height(mut self, min_height: Option<f32>) -> TextBox {
        self.set_min_height(min_height);
        self
    }

    /// The least height its text's rectangle keeps, when it has one.
    pub fn min_height(&self) -> Option<f32> {
        self.min_height
    }

    pub fn fixed_width(&self) -> Option<bool> {
        self.fixed_width
    }
    pub fn with_fixed_width(mut self, mode: Option<bool>) -> Self {
        self.fixed_width = mode;
        self
    }
    pub(crate) fn set_fixed_width(&mut self, mode: Option<bool>) {
        self.fixed_width = mode;
    }

    pub(crate) fn set_min_height(&mut self, min_height: Option<f32>) {
        self.min_height = min_height
            .filter(|h| h.is_finite() && *h > 0.)
            .map(|h| h.min(TextBox::MAX_HEIGHT));
    }

    /// The same box with this border, as it was stored.
    pub fn with_border(self, border: Option<Tint>) -> TextBox {
        TextBox { border, ..self }
    }

    /// The same box with this background, as it was stored.
    pub fn with_fill(self, fill: Option<BoxFill>) -> TextBox {
        TextBox { fill, ..self }
    }

    pub fn fill(&self) -> Option<BoxFill> {
        self.fill
    }

    pub(crate) fn set_fill(&mut self, fill: Option<BoxFill>) {
        self.fill = fill;
    }

    /// Its text's colour, size, and alignment.
    pub fn text(&self) -> BoxText {
        self.text
    }

    /// The same box with this look of its text, as it was stored.
    pub fn with_text(self, text: BoxText) -> TextBox {
        TextBox { text, ..self }
    }

    pub(crate) fn set_text(&mut self, text: BoxText) {
        self.text = text;
    }

    /// What frames it, as stored. A box that paints plain by rule still
    /// keeps its own choice.
    pub fn frame(&self) -> BoxFrame {
        self.frame
    }

    /// The same box with this frame, as it was stored.
    pub fn with_frame(self, frame: BoxFrame) -> TextBox {
        TextBox { frame, ..self }
    }

    pub(crate) fn set_frame(&mut self, frame: BoxFrame) {
        self.frame = frame;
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

    /// Whether it is locked, so a drag neither moves it nor picks it.
    pub fn locked(&self) -> bool {
        self.locked
    }

    /// The same box locked or not, as a stored row says.
    pub fn with_locked(mut self, locked: bool) -> TextBox {
        self.locked = locked;
        self
    }

    pub(crate) fn set_locked(&mut self, locked: bool) {
        self.locked = locked;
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
            fill: None,
            text: BoxText::default(),
            group: None,
            locked: false,
            frame: BoxFrame::Card,
            min_height: None,
            fixed_width: None,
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
