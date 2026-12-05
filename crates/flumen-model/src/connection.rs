//! A line on a note: an M12 connection between two boxes, or a line or an
//! arrow drawn with the draw tools. Each end sits on a box, on a shape, or
//! free, with its own arrowhead, so an arrow dropped on a box is the same
//! record as a connection made from a box's handle.

use crate::id::{BoxId, ConnectionId, GroupId, ShapeId, SpaceId};
use crate::ink::{InkAnchor, InkColor};
use crate::shape::Look;
use crate::tag::TagColor;

/// The most characters a label keeps.
pub const LABEL_MAX: usize = 200;

/// The edge of a box a connection meets, at that edge's middle.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum BoxSide {
    Top,
    Right,
    Bottom,
    Left,
}

impl BoxSide {
    pub const ALL: [BoxSide; 4] = [BoxSide::Top, BoxSide::Right, BoxSide::Bottom, BoxSide::Left];

    /// The stable name stored in the database and written to a `.canvas`
    /// file, which uses the same four words.
    pub fn key(self) -> &'static str {
        match self {
            BoxSide::Top => "top",
            BoxSide::Right => "right",
            BoxSide::Bottom => "bottom",
            BoxSide::Left => "left",
        }
    }

    pub fn from_key(key: &str) -> Option<BoxSide> {
        BoxSide::ALL.into_iter().find(|side| side.key() == key)
    }

    /// The way out of the box from this side.
    pub fn outward(self) -> [f32; 2] {
        match self {
            BoxSide::Top => [0., -1.],
            BoxSide::Right => [1., 0.],
            BoxSide::Bottom => [0., 1.],
            BoxSide::Left => [-1., 0.],
        }
    }
}

/// What a connection's end shows.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Head {
    None,
    Arrow,
}

impl Head {
    /// The stable name stored in the database and written to a `.canvas`
    /// file, which uses the same two words.
    pub fn key(self) -> &'static str {
        match self {
            Head::None => "none",
            Head::Arrow => "arrow",
        }
    }

    pub fn from_key(key: &str) -> Option<Head> {
        [Head::None, Head::Arrow]
            .into_iter()
            .find(|head| head.key() == key)
    }
}

/// How a line runs between its ends.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum LineStyle {
    Curve,
    Straight,
    Elbow,
}

impl LineStyle {
    pub const ALL: [LineStyle; 3] = [LineStyle::Straight, LineStyle::Curve, LineStyle::Elbow];

    pub fn key(self) -> &'static str {
        match self {
            LineStyle::Curve => "curve",
            LineStyle::Straight => "straight",
            LineStyle::Elbow => "elbow",
        }
    }

    pub fn from_key(key: &str) -> Option<LineStyle> {
        LineStyle::ALL.into_iter().find(|line| line.key() == key)
    }
}

/// A colour a connection or a box's border takes: the text's, which follows
/// the theme, or one of the tag chips' eight. A box's border can also be
/// an exact colour from elsewhere, such as an imported canvas's, which
/// paints as it is in both palettes; anything else that takes a tint keeps
/// the palette colour nearest it (`palette`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Tint {
    Text,
    Tag(TagColor),
    Hex([u8; 3]),
}

impl Tint {
    /// Every tint, in the order the floating bar shows them.
    pub const ALL: [Tint; 9] = [
        Tint::Text,
        Tint::Tag(TagColor::Red),
        Tint::Tag(TagColor::Orange),
        Tint::Tag(TagColor::Yellow),
        Tint::Tag(TagColor::Green),
        Tint::Tag(TagColor::Teal),
        Tint::Tag(TagColor::Blue),
        Tint::Tag(TagColor::Purple),
        Tint::Tag(TagColor::Pink),
    ];

    /// The stable name stored in the database: a palette name, or an
    /// exact colour's `#rrggbb`.
    pub fn key(self) -> String {
        match self {
            Tint::Hex(rgb) => crate::ink::hex(rgb),
            palette => palette.palette_key().to_owned(),
        }
    }

    /// The palette name of this tint, or of the palette colour nearest an
    /// exact one.
    pub fn palette_key(self) -> &'static str {
        match self.palette() {
            Tint::Tag(color) => color.key(),
            _ => "text",
        }
    }

    pub fn from_key(key: &str) -> Option<Tint> {
        if let Some(rgb) = key.strip_prefix('#').and(crate::ink::parse_hex(key)) {
            return Some(Tint::Hex(rgb));
        }
        Tint::ALL.into_iter().find(|tint| tint.palette_key() == key)
    }

    /// This tint, or the palette colour nearest an exact one.
    pub fn palette(self) -> Tint {
        match self {
            Tint::Hex(rgb) => Tint::nearest(rgb),
            palette => palette,
        }
    }

    /// The palette colour a colour from elsewhere reads as: by its hue, or
    /// the text's colour for a grey, black, or white, which has none.
    pub fn nearest(rgb: [u8; 3]) -> Tint {
        let [r, g, b] = rgb.map(|c| f32::from(c) / 255.);
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let chroma = max - min;
        if chroma < 0.12 {
            return Tint::Text;
        }
        let hue = if max == r {
            60. * ((g - b) / chroma).rem_euclid(6.)
        } else if max == g {
            60. * ((b - r) / chroma + 2.)
        } else {
            60. * ((r - g) / chroma + 4.)
        };
        // Each palette colour's hue, as the theme paints it.
        const HUES: [(f32, TagColor); 8] = [
            (0., TagColor::Red),
            (30., TagColor::Orange),
            (52., TagColor::Yellow),
            (125., TagColor::Green),
            (178., TagColor::Teal),
            (218., TagColor::Blue),
            (272., TagColor::Purple),
            (325., TagColor::Pink),
        ];
        let apart = |a: f32| {
            let d = (hue - a).abs();
            d.min(360. - d)
        };
        let nearest = HUES
            .iter()
            .min_by(|a, b| apart(a.0).total_cmp(&apart(b.0)))
            .map_or(TagColor::Red, |(_, color)| *color);
        Tint::Tag(nearest)
    }

    /// The tint after this one in `ALL`, wrapping round, which a key steps
    /// through.
    pub fn next(self) -> Tint {
        let at = Tint::ALL.iter().position(|tint| *tint == self).unwrap_or(0);
        Tint::ALL[(at + 1) % Tint::ALL.len()]
    }
}

/// Where one end of a line sits.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum EndAt {
    /// The middle of a side of a text box or an image.
    Box { textbox: BoxId, side: BoxSide },
    /// The middle of a side of a shape.
    Shape { shape: ShapeId, side: BoxSide },
    /// Nowhere in particular, in page units from the line's anchor's origin.
    Free { at: [f32; 2] },
}

/// One end of a line.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct End {
    pub at: EndAt,
    pub head: Head,
}

impl End {
    pub fn on_box(textbox: BoxId, side: BoxSide, head: Head) -> End {
        End {
            at: EndAt::Box { textbox, side },
            head,
        }
    }

    /// The box this end sits on, when it sits on one.
    pub fn textbox(&self) -> Option<BoxId> {
        match self.at {
            EndAt::Box { textbox, .. } => Some(textbox),
            _ => None,
        }
    }

    /// The shape this end sits on, when it sits on one.
    pub fn shape(&self) -> Option<ShapeId> {
        match self.at {
            EndAt::Shape { shape, .. } => Some(shape),
            _ => None,
        }
    }

    /// The side this end meets, when it sits on a box or a shape.
    pub fn side(&self) -> Option<BoxSide> {
        match self.at {
            EndAt::Box { side, .. } | EndAt::Shape { side, .. } => Some(side),
            EndAt::Free { .. } => None,
        }
    }
}

/// Two ends may not sit on one box or on one shape.
fn ends_fit(from: End, to: End) -> bool {
    let same_box = from.textbox().is_some() && from.textbox() == to.textbox();
    let same_shape = from.shape().is_some() && from.shape() == to.shape();
    !(same_box || same_shape)
}

/// A line on a note. On a canvas a free end is in canvas units, and on Pages
/// `anchor` carries the line with its text, as a stroke's does. Several lines
/// may join the same two boxes.
#[derive(Clone, PartialEq, Debug)]
pub struct Connection {
    id: ConnectionId,
    space: SpaceId,
    from: End,
    to: End,
    look: Look,
    label: String,
    line: LineStyle,
    /// Paint order, shared with the strokes and shapes of its Space.
    seq: u64,
    anchor: InkAnchor,
    group: Option<GroupId>,
    /// Whether it is locked in place.
    locked: bool,
    /// Where the line bends through, in page units from the middle of its
    /// two ends, so the bend follows when the ends move. `None` runs it as
    /// its style does. An elbowed line ignores it.
    bend: Option<[f32; 2]>,
}

/// What a change to a connection sets.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ConnectionChange {
    Tint(Tint),
    Heads { from: Head, to: Head },
    Label(String),
}

impl Connection {
    /// Rebuilds a stored connection, with the look a line between two boxes
    /// has always had, on the bare canvas. `None` for one that joins a box
    /// or a shape to itself. The label is cleaned as a typed one is.
    #[expect(clippy::too_many_arguments, reason = "one argument per stored column")]
    pub fn from_stored(
        id: ConnectionId,
        space: SpaceId,
        from: End,
        to: End,
        tint: Tint,
        label: &str,
        line: LineStyle,
        seq: u64,
    ) -> Option<Connection> {
        ends_fit(from, to).then(|| Connection {
            id,
            space,
            from,
            to,
            look: Look::plain_line(InkColor::Tint(tint)),
            label: clean_label(label),
            line,
            seq,
            anchor: InkAnchor::Canvas { origin: [0., 0.] },
            group: None,
            locked: false,
            bend: None,
        })
    }

    /// The same line with a stored look, anchor, and group.
    pub fn styled(mut self, look: Look, anchor: InkAnchor, group: Option<GroupId>) -> Connection {
        self.look = look.clamped();
        self.anchor = anchor;
        self.group = group;
        self
    }

    /// A new connection has one arrowhead, at its end, the text's colour,
    /// and no label.
    pub(crate) fn new(
        space: SpaceId,
        from: (BoxId, BoxSide),
        to: (BoxId, BoxSide),
        seq: u64,
    ) -> Connection {
        Connection {
            id: ConnectionId::generate(),
            space,
            from: End::on_box(from.0, from.1, Head::None),
            to: End::on_box(to.0, to.1, Head::Arrow),
            look: Look::plain_line(InkColor::Tint(Tint::Text)),
            label: String::new(),
            line: LineStyle::Curve,
            seq,
            anchor: InkAnchor::Canvas { origin: [0., 0.] },
            group: None,
            locked: false,
            bend: None,
        }
    }

    /// A line or an arrow drawn with the draw tools. `None` when both ends
    /// sit on one box or one shape.
    pub(crate) fn drawn(
        space: SpaceId,
        anchor: InkAnchor,
        (from, to): (End, End),
        line: LineStyle,
        look: Look,
        seq: u64,
    ) -> Option<Connection> {
        ends_fit(from, to).then(|| Connection {
            id: ConnectionId::generate(),
            space,
            from,
            to,
            look: look.clamped(),
            label: String::new(),
            line,
            seq,
            anchor,
            group: None,
            locked: false,
            bend: None,
        })
    }

    pub(crate) fn change(&mut self, change: &ConnectionChange) {
        match change {
            ConnectionChange::Tint(tint) => self.look.stroke = InkColor::Tint(*tint),
            ConnectionChange::Heads { from, to } => {
                self.from.head = *from;
                self.to.head = *to;
            }
            ConnectionChange::Label(label) => self.label = clean_label(label),
        }
    }

    pub fn id(&self) -> ConnectionId {
        self.id
    }

    pub fn space(&self) -> SpaceId {
        self.space
    }

    pub fn from(&self) -> End {
        self.from
    }

    pub fn to(&self) -> End {
        self.to
    }

    /// The palette colour the line is, or the text's for a custom colour,
    /// which the floating bar has no button for.
    pub fn tint(&self) -> Tint {
        match self.look.stroke {
            InkColor::Tint(tint) => tint,
            _ => Tint::Text,
        }
    }

    pub fn look(&self) -> Look {
        self.look
    }

    pub fn anchor(&self) -> InkAnchor {
        self.anchor
    }

    pub fn group(&self) -> Option<GroupId> {
        self.group
    }

    /// Whether it is locked, so a drag neither moves it nor picks it.
    pub fn locked(&self) -> bool {
        self.locked
    }

    /// The same line locked or not, as a stored row says.
    pub fn with_locked(mut self, locked: bool) -> Connection {
        self.locked = locked;
        self
    }

    /// Where the line bends through, from the middle of its ends.
    pub fn bend(&self) -> Option<[f32; 2]> {
        self.bend
    }

    /// The same line bent as a stored row says. A bend that isn't finite
    /// is dropped.
    pub fn with_bend(mut self, bend: Option<[f32; 2]>) -> Connection {
        self.set_bend(bend);
        self
    }

    pub(crate) fn set_bend(&mut self, bend: Option<[f32; 2]>) {
        self.bend = bend.filter(|bend| crate::shape::within_reach(bend));
    }

    pub(crate) fn set_locked(&mut self, locked: bool) {
        self.locked = locked;
    }

    pub(crate) fn set_look(&mut self, look: Look) {
        self.look = look.clamped();
    }

    pub(crate) fn set_line(&mut self, line: LineStyle) {
        self.line = line;
    }

    pub(crate) fn set_heads(&mut self, from: Head, to: Head) {
        self.from.head = from;
        self.to.head = to;
    }

    pub(crate) fn set_seq(&mut self, seq: u64) {
        self.seq = seq;
    }

    pub(crate) fn set_group(&mut self, group: Option<GroupId>) {
        self.group = group;
    }

    pub(crate) fn set_anchor(&mut self, anchor: InkAnchor) {
        self.anchor = anchor;
    }

    /// Gives the line another id and ends, as taking a file's marks does,
    /// which renames what the ends sit on.
    pub(crate) fn set_id(&mut self, id: ConnectionId, from: End, to: End) {
        self.id = id;
        self.from = from;
        self.to = to;
    }

    /// Gives the line a new place. The ends keep their arrowheads, and when
    /// both would sit on one box or shape the line keeps the ends it had.
    pub(crate) fn place(&mut self, anchor: InkAnchor, from: EndAt, to: EndAt) {
        let ends = (
            End {
                at: from,
                head: self.from.head,
            },
            End {
                at: to,
                head: self.to.head,
            },
        );
        self.anchor = anchor;
        if ends_fit(ends.0, ends.1) {
            (self.from, self.to) = ends;
        }
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn line(&self) -> LineStyle {
        self.line
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// Whether either end is on `textbox`.
    pub fn touches(&self, textbox: BoxId) -> bool {
        self.from.textbox() == Some(textbox) || self.to.textbox() == Some(textbox)
    }

    /// Whether either end is on `shape`.
    pub fn touches_shape(&self, shape: ShapeId) -> bool {
        self.from.shape() == Some(shape) || self.to.shape() == Some(shape)
    }
}

/// A label as it is kept: one line of plain text, with line breaks and tabs
/// as spaces, no other control characters, no outer spaces, and at most
/// `LABEL_MAX` characters.
pub fn clean_label(text: &str) -> String {
    let line: String = text
        .chars()
        .filter_map(|c| match c {
            '\n' | '\r' | '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect();
    line.trim()
        .chars()
        .take(LABEL_MAX)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bx(n: u8) -> BoxId {
        BoxId::from_bytes(&[n; 16]).unwrap()
    }

    fn end(n: u8) -> End {
        End::on_box(bx(n), BoxSide::Left, Head::None)
    }

    #[test]
    fn a_stored_connection_never_joins_a_box_to_itself() {
        let make = |from, to| {
            Connection::from_stored(
                ConnectionId::from_bytes(&[3; 16]).unwrap(),
                SpaceId::from_bytes(&[4; 16]).unwrap(),
                from,
                to,
                Tint::Text,
                "",
                LineStyle::Curve,
                0,
            )
        };
        assert!(make(end(1), end(2)).is_some());
        assert!(make(end(1), end(1)).is_none());
    }

    #[test]
    fn a_label_is_one_clean_line() {
        assert_eq!(clean_label("  one\ntwo\tthree\u{7}  "), "one two three");
        assert_eq!(clean_label(" \n "), "");
        assert_eq!(clean_label(&"é".repeat(500)).chars().count(), LABEL_MAX);
    }

    #[test]
    fn keys_round_trip_and_tints_step_round() {
        for side in BoxSide::ALL {
            assert_eq!(BoxSide::from_key(side.key()), Some(side));
        }
        for tint in Tint::ALL {
            assert_eq!(Tint::from_key(&tint.key()), Some(tint));
        }
        let exact = Tint::Hex([0xff, 0x88, 0x00]);
        assert_eq!(exact.key(), "#ff8800");
        assert_eq!(Tint::from_key("#ff8800"), Some(exact));
        assert_eq!(exact.palette(), Tint::Tag(TagColor::Orange));
        assert_eq!(exact.palette_key(), "orange");
        assert_eq!(Tint::from_key("ff8800"), None);
        assert_eq!(Head::from_key("arrow"), Some(Head::Arrow));
        for line in LineStyle::ALL {
            assert_eq!(LineStyle::from_key(line.key()), Some(line));
        }
        assert_eq!(LineStyle::from_key("wavy"), None);
        assert_eq!(Tint::ALL[8].next(), Tint::Text);
    }
}
