//! A line pulled from a box or a shape and let go on empty canvas opens a
//! small menu there, which makes what the line joins: a box or a flashcard,
//! already joined, as one undo step. `Esc` or a press elsewhere closes it and
//! makes nothing. While `Ctrl+L` aims, `N` makes a joined box beside the box
//! the line starts from, and `F` a joined flashcard.

use crate::i18n::tx;
use flumen_model::{BlockKind, BoxHolds, BoxSide, Edit, EndAt, Selected, TextBox, box_pad};
use gpui::{Context, Pixels, Point, Window};

use super::DocumentEditor;
use super::connect::{box_edges, box_end};
use super::layout::BlockStyle;
use super::pointer::Pointer;
use super::shape_link::Node;
use super::surface::PagePoint;
use crate::context_menu::MenuRow;

/// How far, in window pixels, a line must be pulled from where it starts
/// before letting go on empty canvas opens the menu; a click on a handle
/// makes nothing.
const PULLED: f32 = 24.;
/// How far beside the box it starts from `N` puts a joined box, in canvas
/// units.
const BESIDE: f32 = 80.;

/// What the menu makes at the end of a line. A note card opens the note
/// picker first, which makes the card once a note is chosen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Joins {
    Box,
    Card,
    Note,
}

impl Joins {
    fn kind(self) -> BlockKind {
        match self {
            Joins::Box | Joins::Note => BlockKind::Paragraph,
            Joins::Card => BlockKind::Card,
        }
    }
}

/// The menu's rows: each one's probe, its name, and what it makes.
const JOINS: [(&str, &str, Joins); 3] = [
    ("menu-join-box", tx("Box"), Joins::Box),
    ("menu-join-card", tx("Flashcard"), Joins::Card),
    ("menu-join-note", tx("Note card"), Joins::Note),
];

/// Where a line let go on empty canvas ends: what it was pulled from, by
/// which side, and where it was let go.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct LooseEnd {
    pub from: Node,
    pub side: BoxSide,
    pub at: PagePoint,
}

/// The side of a new box at `at` that faces back to `start`, where the line
/// comes from: the one across from the way it was pulled.
fn side_facing(start: [f32; 2], at: [f32; 2]) -> BoxSide {
    let (dx, dy) = (at[0] - start[0], at[1] - start[1]);
    match dx.abs() >= dy.abs() {
        true if dx >= 0. => BoxSide::Left,
        true => BoxSide::Right,
        false if dy >= 0. => BoxSide::Top,
        false => BoxSide::Bottom,
    }
}

/// Where a new box's text goes so the middle of its side `back`, frame and
/// all, sits at `at`: `size` is its text's size, and `pad` its frame's.
fn origin_for(at: [f32; 2], back: BoxSide, [w, h]: [f32; 2], [px, py]: [f32; 2]) -> [f32; 2] {
    let [x, y] = at;
    match back {
        BoxSide::Left => [x + px, y - h / 2.],
        BoxSide::Right => [x - px - w, y - h / 2.],
        BoxSide::Top => [x - w / 2., y + py],
        BoxSide::Bottom => [x - w / 2., y - py - h],
    }
}

impl DocumentEditor {
    /// Where a line pulled from `from`'s `side` starts on the page.
    fn line_start(&self, from: Node, side: BoxSide, cx: &Context<Self>) -> Option<[f32; 2]> {
        let frame = self.frame.as_ref()?;
        match from {
            Node::Box(id) => {
                let column = frame.boxes().iter().find(|column| column.id == id)?;
                Some(box_end(box_edges(column), side, flumen_model::Head::None))
            }
            Node::Shape(id) => self.shape_side(frame, id, side, cx),
        }
    }

    /// A line let go on empty canvas at `to`: opens the menu there, once it
    /// was pulled far enough from where it starts. False when it wasn't, so
    /// it makes nothing.
    pub(super) fn open_joined_menu(
        &mut self,
        from: Node,
        side: BoxSide,
        to: PagePoint,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.pdf {
            return false;
        }
        let Some([sx, sy]) = self.line_start(from, side, cx) else {
            return false;
        };
        let start = self.view.to_window(PagePoint::new(sx, sy));
        let at: Point<Pixels> = self.view.to_window(to);
        let d = at - start;
        if f32::from(d.x).hypot(f32::from(d.y)) < PULLED {
            return false;
        }
        self.layer_menu = Some(super::layer_menu::EditorMenu {
            at,
            kind: super::layer_menu::MenuKind::Joined(LooseEnd { from, side, at: to }),
        });
        cx.notify();
        true
    }

    /// The menu's rows for a line let go at `end`.
    pub(super) fn joined_rows(&self, end: LooseEnd) -> Vec<MenuRow<Self>> {
        JOINS
            .into_iter()
            .map(|(probe, name, joins)| {
                MenuRow::new(probe, name, move |e: &mut Self, w, cx| {
                    e.make_joined(end, joins, w, cx)
                })
            })
            .collect()
    }

    /// Makes what `joins` names at the end of a line, joined to where the
    /// line was pulled from, as one undo step, with the caret in it.
    pub(super) fn make_joined(
        &mut self,
        end: LooseEnd,
        joins: Joins,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(start) = self.line_start(end.from, end.side, cx) else {
            return;
        };
        let at = end.at.coords();
        let back = side_facing(start, at);
        let kind = joins.kind();
        let line = f32::from(BlockStyle::of(kind).line_height);
        // A card shows its question and answer; a box starts one line tall
        // and as narrow as nothing typed, and grows as it is written in.
        let (size, holds) = match joins {
            Joins::Card => ([TextBox::NEW_WIDTH, line * 3.], BoxHolds::Card),
            Joins::Box => ([8., line], BoxHolds::Text),
            Joins::Note => (flumen_model::NOTE_CARD_SIZE, BoxHolds::Text),
        };
        let pad = box_pad(self.next_frame(), holds, false);
        let from = match end.from {
            Node::Box(textbox) => EndAt::Box {
                textbox,
                side: end.side,
            },
            Node::Shape(shape) => EndAt::Shape {
                shape,
                side: end.side,
            },
        };
        let origin = origin_for(at, back, size, pad);
        if joins == Joins::Note {
            let place = super::embed::CardPlace::Joined {
                from,
                side: back,
                origin,
                at: self.view.to_window(end.at) - self.view.viewport().origin,
            };
            self.open_card_pick(place, window, cx);
            return;
        }
        let edit = Edit::AddJoinedBox {
            from,
            origin,
            kind,
            side: back,
        };
        // A press on the menu's row took the keys; the new box's caret wants
        // them back.
        window.focus(&self.focus, cx);
        self.begin_input();
        if !self.commit(Selected::Nothing, edit, window, cx) {
            return;
        }
        if let Some(&Pointer::Editing { textbox }) = self.canvas.as_ref().map(|c| &c.pointer) {
            self.style_new_box(textbox, cx);
            if joins == Joins::Box {
                self.fit_box(textbox, window, cx);
            }
        }
        self.reveal = true;
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    /// `N` while `Ctrl+L` aims: a new box beside the box the line starts
    /// from, to its right, joined to it, with the caret in it.
    pub(super) fn aim_new_box(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.aim_new(Joins::Box, window, cx);
    }

    /// `F` while `Ctrl+L` aims: a new flashcard there, as `N` makes a box.
    pub(super) fn aim_new_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.aim_new(Joins::Card, window, cx);
    }

    fn aim_new(&mut self, joins: Joins, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Pointer::Aiming { from, .. }) = self.canvas.as_ref().map(|c| c.pointer.clone())
        else {
            return;
        };
        let Some(start) = self.line_start(Node::Box(from), BoxSide::Right, cx) else {
            return;
        };
        let end = LooseEnd {
            from: Node::Box(from),
            side: BoxSide::Right,
            at: PagePoint::new(start[0] + BESIDE, start[1]),
        };
        self.make_joined(end, joins, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_box_faces_back_the_way_its_line_was_pulled() {
        assert_eq!(side_facing([0., 0.], [100., 20.]), BoxSide::Left);
        assert_eq!(side_facing([0., 0.], [-100., 20.]), BoxSide::Right);
        assert_eq!(side_facing([0., 0.], [10., 90.]), BoxSide::Top);
        assert_eq!(side_facing([0., 0.], [10., -90.]), BoxSide::Bottom);
    }

    #[test]
    fn the_side_a_line_enters_sits_where_it_was_let_go() {
        let (size, pad) = ([100., 20.], [16., 12.]);
        assert_eq!(
            origin_for([500., 300.], BoxSide::Left, size, pad),
            [516., 290.]
        );
        assert_eq!(
            origin_for([500., 300.], BoxSide::Right, size, pad),
            [384., 290.]
        );
        assert_eq!(
            origin_for([500., 300.], BoxSide::Top, size, pad),
            [450., 312.]
        );
        assert_eq!(
            origin_for([500., 300.], BoxSide::Bottom, size, pad),
            [450., 268.]
        );
    }
}
