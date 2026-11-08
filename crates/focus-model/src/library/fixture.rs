use super::*;
use crate::{
    BlockKind, DeleteBy, HeadingLevel, InkAnchor, InkColor, InkWidth, InsertBy, Lifecycle, MarkSet,
    MarkSpan, Marks, OrderKey, Point, TextRange,
};

pub(super) type Lib = Library<Vec<Vec<Change>>>;

pub(super) const NOW: Timestamp = Timestamp::from_millis(1000);
pub(super) const P: BlockKind = BlockKind::Paragraph;
pub(super) const H1: BlockKind = BlockKind::Heading(HeadingLevel::One);
pub(super) const BULLET: BlockKind = BlockKind::Bulleted;
pub(super) const CODE: BlockKind = BlockKind::Code;

pub(super) fn space_id() -> SpaceId {
    SpaceId::from_bytes(&[0xaa; 16]).unwrap()
}

pub(super) fn id(n: u8) -> BlockId {
    BlockId::from_bytes(&[n; 16]).unwrap()
}

pub(super) fn space_at(updated: i64) -> Space {
    Space::from_stored(
        space_id(),
        Layout::Pages,
        None,
        Lifecycle::Active,
        Timestamp::from_millis(0),
        Timestamp::from_millis(updated),
    )
    .unwrap()
}

pub(super) fn block(
    id: BlockId,
    order: &[u8],
    kind: BlockKind,
    text: &str,
    spans: &[MarkSpan],
) -> Block {
    Block::from_stored(
        id,
        space_id(),
        OrderKey::from_bytes(order.to_vec()).unwrap(),
        kind,
        text.into(),
        Marks::from_spans(text, spans).unwrap(),
    )
    .unwrap()
}

/// Block `n` has id `[n; 16]` and key `[n * 0x10]`.
pub(super) fn lib_with(blocks: &[(BlockKind, &str)]) -> Lib {
    lib_with_ink(blocks, &[])
}

/// Like `lib_with`, plus stroke `n` at `anchors[n - 1]` with seq `n - 1`.
pub(super) fn lib_with_ink(blocks: &[(BlockKind, &str)], anchors: &[InkAnchor]) -> Lib {
    let blocks = blocks
        .iter()
        .zip(1u8..)
        .map(|((kind, text), n)| block(id(n), &[n * 0x10], *kind, text, &[]))
        .collect();
    let strokes = anchors
        .iter()
        .zip(1u8..)
        .map(|(anchor, n)| stroke(n, *anchor))
        .collect();
    Library::open(
        Snapshot {
            spaces: vec![space_at(0)],
            ui: UiState::new(Page::Spaces, Some(space_id())),
            open_document: Some(Document::from_stored(space_id(), blocks, strokes).unwrap()),
        },
        vec![],
    )
}

pub(super) fn sid(n: u8) -> StrokeId {
    StrokeId::from_bytes(&[0x50 + n; 16]).unwrap()
}

/// Stroke `n` as `lib_with_ink` stores it, at `anchor`.
pub(super) fn stroke(n: u8, anchor: InkAnchor) -> Stroke {
    Stroke::from_stored(
        sid(n),
        space_id(),
        anchor,
        InkWidth::Medium,
        InkColor::Ink,
        u64::from(n) - 1,
        vec![[0.0, 0.0], [2.0, 1.0]],
    )
    .unwrap()
}

pub(super) fn text_ink(block: BlockId, at: u32) -> InkAnchor {
    InkAnchor::Text { block, at }
}

pub(super) fn margin_ink(block: BlockId, at: u32) -> InkAnchor {
    InkAnchor::Margin { block, at }
}

/// Every stroke's anchor, in stroke id order.
pub(super) fn ink(lib: &Lib) -> Vec<(StrokeId, InkAnchor)> {
    doc(lib).strokes().map(|s| (s.id(), s.anchor())).collect()
}

pub(super) fn changed(id: BlockId, order: &[u8], kind: BlockKind, text: &str) -> Change {
    Change::Block(block(id, order, kind, text, &[]))
}

pub(super) fn removed(id: BlockId) -> Change {
    Change::BlockRemoved {
        space: space_id(),
        id,
    }
}

pub(super) fn touched() -> Change {
    Change::Space(space_at(1000))
}

pub(super) fn at(n: u8, offset: u32) -> Point {
    Point {
        block: id(n),
        offset,
    }
}

pub(super) fn caret(point: Point) -> Selection {
    Selection::caret(point)
}

pub(super) fn doc(lib: &Lib) -> &Document {
    lib.document(space_id()).unwrap()
}

pub(super) fn range(lib: &Lib, a: Point, b: Point) -> TextRange {
    doc(lib).range(a, b).unwrap()
}

/// The block at `ix`, for ids the edit minted.
pub(super) fn id_at(lib: &Lib, ix: usize) -> BlockId {
    doc(lib).get(ix).unwrap().id()
}

pub(super) fn blocks(lib: &Lib) -> Vec<(BlockKind, String)> {
    doc(lib)
        .iter()
        .map(|(b, _)| (b.kind(), b.text().to_owned()))
        .collect()
}

pub(super) fn recorded(lib: &mut Lib) -> Vec<Vec<Change>> {
    std::mem::take(&mut lib.sink)
}

pub(super) fn apply_at(lib: &mut Lib, at: Selection, edit: Edit) -> Option<Selection> {
    lib.edit(space_id(), at, edit, NOW)
}

pub(super) fn type_text(
    lib: &mut Lib,
    point: Point,
    text: &str,
    by: InsertBy,
) -> Option<Selection> {
    let edit = Edit::Insert {
        range: range(lib, point, point),
        text: text.into(),
        marks: MarkSet::EMPTY,
        by,
    };
    apply_at(lib, caret(point), edit)
}

pub(super) fn enter(lib: &mut Lib, point: Point) -> Option<Selection> {
    let edit = Edit::Break {
        range: range(lib, point, point),
    };
    apply_at(lib, caret(point), edit)
}

pub(super) fn delete(lib: &mut Lib, a: Point, b: Point, by: DeleteBy) -> Option<Selection> {
    let edit = Edit::Delete {
        range: range(lib, a, b),
        by,
    };
    apply_at(lib, caret(b), edit)
}

pub(super) fn backspace_at_start(lib: &mut Lib, n: u8) -> Option<Selection> {
    apply_at(
        lib,
        caret(at(n, 0)),
        Edit::BackspaceAtStart { block: id(n) },
    )
}
