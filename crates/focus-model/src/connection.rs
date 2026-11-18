//! A line that joins two boxes on a canvas. Each end names its box, the side
//! it meets, and its own arrowhead, and the line has a style, so M13's
//! straight and elbowed arrows extend this record instead of replacing it.

use crate::id::{BoxId, ConnectionId, SpaceId};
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

/// How a connection runs between its ends. M13 adds straight and elbowed.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum LineStyle {
    Curve,
}

impl LineStyle {
    pub fn key(self) -> &'static str {
        match self {
            LineStyle::Curve => "curve",
        }
    }

    pub fn from_key(key: &str) -> Option<LineStyle> {
        (key == "curve").then_some(LineStyle::Curve)
    }
}

/// A colour a connection or a box's border takes: the text's, which follows
/// the theme, or one of the tag chips' eight.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Tint {
    Text,
    Tag(TagColor),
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

    /// The stable name stored in the database.
    pub fn key(self) -> &'static str {
        match self {
            Tint::Text => "text",
            Tint::Tag(color) => color.key(),
        }
    }

    pub fn from_key(key: &str) -> Option<Tint> {
        Tint::ALL.into_iter().find(|tint| tint.key() == key)
    }

    /// The tint after this one in `ALL`, wrapping round, which a key steps
    /// through.
    pub fn next(self) -> Tint {
        let at = Tint::ALL.iter().position(|tint| *tint == self).unwrap_or(0);
        Tint::ALL[(at + 1) % Tint::ALL.len()]
    }
}

/// One end of a connection.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct End {
    pub textbox: BoxId,
    pub side: BoxSide,
    pub head: Head,
}

/// A line from one box to another. Its two boxes are different boxes of its
/// Space. Several connections may join the same two boxes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Connection {
    id: ConnectionId,
    space: SpaceId,
    from: End,
    to: End,
    tint: Tint,
    label: String,
    line: LineStyle,
    /// Paint order: a newer connection paints over an older one.
    seq: u64,
}

/// What a change to a connection sets.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ConnectionChange {
    Tint(Tint),
    Heads { from: Head, to: Head },
    Label(String),
}

impl Connection {
    /// Rebuilds a stored connection. `None` for one that joins a box to
    /// itself. The label is cleaned as a typed one is.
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
        (from.textbox != to.textbox).then(|| Connection {
            id,
            space,
            from,
            to,
            tint,
            label: clean_label(label),
            line,
            seq,
        })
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
            from: End {
                textbox: from.0,
                side: from.1,
                head: Head::None,
            },
            to: End {
                textbox: to.0,
                side: to.1,
                head: Head::Arrow,
            },
            tint: Tint::Text,
            label: String::new(),
            line: LineStyle::Curve,
            seq,
        }
    }

    pub(crate) fn change(&mut self, change: &ConnectionChange) {
        match change {
            ConnectionChange::Tint(tint) => self.tint = *tint,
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

    pub fn tint(&self) -> Tint {
        self.tint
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
        self.from.textbox == textbox || self.to.textbox == textbox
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
        End {
            textbox: bx(n),
            side: BoxSide::Left,
            head: Head::None,
        }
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
            assert_eq!(Tint::from_key(tint.key()), Some(tint));
        }
        assert_eq!(Head::from_key("arrow"), Some(Head::Arrow));
        assert_eq!(LineStyle::from_key("elbow"), None, "not until M13");
        assert_eq!(Tint::ALL[8].next(), Tint::Text);
    }
}
