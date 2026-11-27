//! Connection handles on shapes, as text boxes and images have. A shape
//! under the pointer, or near it, shows four dots past the middle of its
//! sides, turned with it. Dragging one draws a connection to whatever box
//! or shape it is dropped on, the same arrow a box's handle draws. A picked
//! shape shows its frame's handles instead, so the two never meet.

use flumen_model::{
    BoxId, BoxSide, Edit, End, EndAt, Head, InkAnchor, InkColor, LineStyle, Look, NewLine,
    Selected, ShapeId, Tint,
};
use gpui::{App, Context, Pixels, Point, Window, px};

use super::DocumentEditor;
use super::drawn::Placed;
use super::picks::placed_shape;
use super::pointer::Pointer;
use super::surface::{Frame, PagePoint, ViewMap};

/// How far past a side's middle a shape's handle sits, and how near a press
/// must land to take it, in screen pixels, as a box's are.
const OUT: Pixels = px(19.);
const REACH: Pixels = px(9.);

/// What a connection being dragged starts from or would land on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Node {
    Box(BoxId),
    Shape(ShapeId),
}

impl Node {
    fn end(self, side: BoxSide, head: Head) -> End {
        match self {
            Node::Box(textbox) => End::on_box(textbox, side, head),
            Node::Shape(shape) => End {
                at: EndAt::Shape { shape, side },
                head,
            },
        }
    }
}

/// A shape's four handles on screen: past the middle of each side, out
/// from its centre, so they turn with it.
pub fn handles(placed: &Placed, view: &ViewMap) -> [(BoxSide, Point<Pixels>); 4] {
    let screen = |[x, y]: [f32; 2]| view.point(gpui::point(px(x), px(y)));
    let centre = screen(placed.centre());
    BoxSide::ALL.map(|side| {
        let mid = screen(placed.side_point(side));
        let (dx, dy) = (f32::from(mid.x - centre.x), f32::from(mid.y - centre.y));
        let length = dx.hypot(dy).max(1.);
        let out = f32::from(OUT);
        (
            side,
            gpui::point(
                mid.x + px(dx / length * out),
                mid.y + px(dy / length * out),
            ),
        )
    })
}

/// Whether `at` lies inside `placed`, grown by `margin` page units on every
/// side, along its own turned axes.
fn inside(placed: &Placed, at: [f32; 2], margin: f32) -> bool {
    let [x, y] = placed.to_box(at);
    x.abs() <= placed.size[0] / 2. + margin && y.abs() <= placed.size[1] / 2. + margin
}

/// The side of `placed` whose middle is nearest `at`.
fn nearest_side(placed: &Placed, at: [f32; 2]) -> BoxSide {
    let distance = |side| {
        let [x, y] = placed.side_point(side);
        (x - at[0]).hypot(y - at[1])
    };
    BoxSide::ALL
        .into_iter()
        .min_by(|a, b| distance(*a).total_cmp(&distance(*b)))
        .unwrap_or(BoxSide::Right)
}

impl DocumentEditor {
    /// Where shape `id` is placed, when a connection may sit on it: not a
    /// frame, and not locked.
    fn linkable(&self, frame: &Frame, id: ShapeId, cx: &App) -> Option<Placed> {
        let shape = self.document(cx).shape(id)?;
        if shape.kind().is_frame() || shape.locked() {
            return None;
        }
        placed_shape(frame, shape)
    }

    /// The topmost shape a connection may sit on with `at` inside it, grown
    /// by `margin` screen pixels, other than `not`.
    fn linkable_at(
        &self,
        frame: &Frame,
        at: PagePoint,
        margin: Pixels,
        not: Option<ShapeId>,
        cx: &App,
    ) -> Option<(ShapeId, Placed)> {
        let margin = f32::from(self.view.page_length(margin));
        self.document(cx)
            .shapes()
            .filter(|shape| Some(shape.id()) != not)
            .filter_map(|shape| {
                let placed = self.linkable(frame, shape.id(), cx)?;
                inside(&placed, at.coords(), margin).then_some((shape.seq(), shape.id(), placed))
            })
            .max_by_key(|(seq, ..)| *seq)
            .map(|(_, id, placed)| (id, placed))
    }

    /// The shape that shows its handles: the one the pointer is near, while
    /// it isn't picked, outside draw mode.
    pub(super) fn shape_showing_handles(&self, cx: &App) -> Option<ShapeId> {
        let canvas = self.canvas.as_ref()?;
        let id = canvas.near_shape?;
        if self.draw.is_some() || self.pdf {
            return None;
        }
        let picked = match &canvas.pointer {
            Pointer::Selected { picked } => picked.shapes().contains(&id),
            Pointer::Idle | Pointer::Pending { .. } | Pointer::Line { .. } => false,
            _ => return None,
        };
        let _ = cx;
        (!picked).then_some(id)
    }

    /// The handle of the shape showing them that `at` lands on.
    pub(super) fn shape_handle_at(
        &self,
        frame: &Frame,
        at: PagePoint,
        cx: &App,
    ) -> Option<(ShapeId, BoxSide)> {
        let id = self.shape_showing_handles(cx)?;
        let placed = self.linkable(frame, id, cx)?;
        let [x, y] = at.coords();
        let at = self.view.point(gpui::point(px(x), px(y)));
        handles(&placed, &self.view).into_iter().find_map(|(side, spot)| {
            ((spot.x - at.x).abs() <= REACH && (spot.y - at.y).abs() <= REACH)
                .then_some((id, side))
        })
    }

    /// The shape that shows its handles once the pointer is at `at`: the
    /// one it is over, else the one it was near while it stays within reach
    /// of that shape's handles. A box under the pointer takes over.
    pub(super) fn shape_near_after(
        &self,
        frame: &Frame,
        at: PagePoint,
        over_box: bool,
        cx: &App,
    ) -> Option<ShapeId> {
        if over_box {
            return None;
        }
        if let Some((id, _)) = self.linkable_at(frame, at, px(0.), None, cx) {
            return Some(id);
        }
        let kept = self.canvas.as_ref()?.near_shape?;
        let placed = self.linkable(frame, kept, cx)?;
        let reach = f32::from(self.view.page_length(OUT + REACH));
        inside(&placed, at.coords(), reach).then_some(kept)
    }

    /// The shape a connection dragged from `from` lands on at `at`, and the
    /// side it enters by: the shape under the pointer or within reach of its
    /// handles.
    pub(super) fn shape_drop(
        &self,
        frame: &Frame,
        at: PagePoint,
        from: Node,
        cx: &App,
    ) -> Option<(ShapeId, BoxSide)> {
        let not = match from {
            Node::Shape(id) => Some(id),
            Node::Box(_) => None,
        };
        let (id, placed) = self.linkable_at(frame, at, OUT + REACH, not, cx)?;
        Some((id, nearest_side(&placed, at.coords())))
    }

    /// Where a shape's side is on the page, for a connection being drawn.
    pub(super) fn shape_side(
        &self,
        frame: &Frame,
        id: ShapeId,
        side: BoxSide,
        cx: &App,
    ) -> Option<[f32; 2]> {
        Some(self.linkable(frame, id, cx)?.side_point(side))
    }

    /// Joins two sides with the arrow a box's handle draws. Two boxes take
    /// the connection a box always has; with a shape at either end it is a
    /// line whose ends sit on what it joins.
    pub(super) fn connect_nodes(
        &mut self,
        from: (Node, BoxSide),
        to: (Node, BoxSide),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let ((Node::Box(a), out), (Node::Box(b), back)) = (from, to) {
            self.add_connection((a, out), (b, back), window, cx);
            return;
        }
        self.begin_input();
        let edit = Edit::AddLine(NewLine {
            anchor: InkAnchor::Canvas { origin: [0., 0.] },
            from: from.0.end(from.1, Head::None),
            to: to.0.end(to.1, Head::Arrow),
            line: LineStyle::Curve,
            look: Look::plain_line(InkColor::Tint(Tint::Text)),
            bend: None,
        });
        self.commit(Selected::Nothing, edit, window, cx);
    }
}
