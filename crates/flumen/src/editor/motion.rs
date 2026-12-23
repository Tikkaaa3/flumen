//! Caret motion. Horizontal moves read only the document. Vertical moves
//! read rows in flow order, so they cross page breaks unchanged. Neither
//! leaves the text box it starts in.

use std::ops::Range;
use std::rc::Rc;

use flumen_model::{Document, Point, TextRange};
use gpui::Pixels;
use unicode_segmentation::UnicodeSegmentation;

use super::layout::{Affinity, BlockLayout};
use super::surface::Spot;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dir {
    Back,
    Forward,
}

impl Dir {
    /// -1 back, 1 forward, along an axis.
    pub fn sign(self) -> f32 {
        match self {
            Dir::Back => -1.,
            Dir::Forward => 1.,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    Grapheme,
    Word,
}

/// One step left or right. At a block edge the step crosses into the
/// neighbouring block of the same text box, and at the document's or the
/// box's edge it stays. On Pages no block is in a box, so only the
/// document's edge stops it.
pub fn horizontal(doc: &Document, at: Point, dir: Dir, unit: Unit) -> Point {
    let Some((ix, block)) = doc.index_of(at.block).zip(doc.block(at.block)) else {
        return at;
    };
    // A folded callout shows its title alone, and the caret skips its body.
    let text = &block.text()[..shown_len(block) as usize];
    let offset = (at.offset as usize).min(text.len());
    let within = match (dir, unit) {
        (Dir::Back, Unit::Grapheme) => text[..offset]
            .grapheme_indices(true)
            .next_back()
            .map(|(start, _)| start),
        (Dir::Forward, Unit::Grapheme) => text[offset..]
            .graphemes(true)
            .next()
            .map(|g| offset + g.len()),
        (Dir::Back, Unit::Word) => word_start_before(text, offset),
        (Dir::Forward, Unit::Word) => word_end_after(text, offset),
    };
    if let Some(offset) = within {
        return Point {
            block: at.block,
            offset: offset as u32,
        };
    }
    let neighbour = match dir {
        Dir::Back => ix.checked_sub(1).and_then(|prev| doc.get(prev)),
        Dir::Forward => doc.get(ix + 1),
    }
    .filter(|next| next.textbox() == block.textbox());
    match (dir, neighbour) {
        (Dir::Back, Some(block)) => Point {
            block: block.id(),
            offset: shown_len(block),
        },
        (Dir::Forward, Some(block)) => Point {
            block: block.id(),
            offset: 0,
        },
        (_, None) => at,
    }
}

/// `at`, kept out of the body a folded callout hides: there it goes to the
/// title's end, so no caret or selection end edits text nobody sees.
pub fn shown_point(doc: &Document, at: Point) -> Point {
    match doc.block(at.block) {
        Some(block) => Point {
            block: at.block,
            offset: at.offset.min(shown_len(block)),
        },
        None => at,
    }
}

/// Both ends of `selection` kept out of a folded body, as `shown_point`.
pub fn shown_selection(
    doc: &Document,
    selection: flumen_model::Selection,
) -> flumen_model::Selection {
    flumen_model::Selection {
        anchor: shown_point(doc, selection.anchor),
        head: shown_point(doc, selection.head),
    }
}

/// How much of a block's text shows: a folded callout's title, or all of
/// it.
pub fn shown_len(block: &flumen_model::Block) -> u32 {
    match block.kind().callout() {
        Some(callout) if callout.folded => flumen_model::callout_parts(block.text()).0.end,
        _ => block.text().len() as u32,
    }
}

/// The start of the word before `offset`, skipping spaces, or `None` at
/// the block start.
pub(crate) fn word_start_before(text: &str, offset: usize) -> Option<usize> {
    if offset == 0 {
        return None;
    }
    Some(
        text[..offset]
            .split_word_bound_indices()
            .rfind(|(_, word)| !word.trim().is_empty())
            .map_or(0, |(start, _)| start),
    )
}

/// The end of the word after `offset`, skipping spaces, or `None` at the
/// block end.
pub(crate) fn word_end_after(text: &str, offset: usize) -> Option<usize> {
    if offset == text.len() {
        return None;
    }
    Some(
        text[offset..]
            .split_word_bound_indices()
            .find(|(_, word)| !word.trim().is_empty())
            .map_or(text.len(), |(start, word)| offset + start + word.len()),
    )
}

/// The range Backspace or Delete removes from a caret. `None` for
/// Backspace at a block start, which has its own edit, and for Delete at
/// the document's end.
pub fn delete_range(doc: &Document, at: Point, dir: Dir, unit: Unit) -> Option<TextRange> {
    if dir == Dir::Back && at.offset == 0 {
        return None;
    }
    let to = horizontal(doc, at, dir, unit);
    (to != at).then(|| doc.range(at, to)).flatten()
}

/// The word around `offset`, for a double-click. Spaces between words
/// count as one word.
pub fn word_at(text: &str, offset: u32) -> (u32, u32) {
    let offset = offset as usize;
    text.split_word_bound_indices()
        .map(|(start, word)| (start, start + word.len()))
        .find(|(start, end)| *start <= offset && offset < *end)
        .or_else(|| {
            text.split_word_bound_indices()
                .next_back()
                .map(|(start, word)| (start, start + word.len()))
                .filter(|(_, end)| *end == offset)
        })
        .map_or((offset as u32, offset as u32), |(start, end)| {
            (start as u32, end as u32)
        })
}

/// `vertical_moved` without saying whether it changed row.
#[cfg(test)]
pub fn vertical(
    at: Spot,
    affinity: Affinity,
    goal_x: Pixels,
    dir: Dir,
    blocks: Range<usize>,
    layout: &mut dyn FnMut(usize) -> Rc<BlockLayout>,
) -> (Spot, Affinity) {
    vertical_moved(at, affinity, goal_x, dir, blocks, layout).0
}

/// One visual row up or down, aiming for `goal_x` on the target row, among
/// `blocks`: every block on Pages, the caret's box on a canvas.
/// `layout` gives a block's layout by index and may shape it on demand, so
/// a move into a block that was only estimated still lands on a real row.
/// On the first or last row it goes to the row's start or end instead, and
/// says false: it moved to no other row.
pub fn vertical_moved(
    at: Spot,
    affinity: Affinity,
    goal_x: Pixels,
    dir: Dir,
    blocks: Range<usize>,
    layout: &mut dyn FnMut(usize) -> Rc<BlockLayout>,
) -> ((Spot, Affinity), bool) {
    match vertical_step(at, affinity, goal_x, dir, blocks, layout) {
        Ok(moved) => (moved, true),
        Err(current) => {
            let edge = match dir {
                Dir::Back => 0,
                Dir::Forward => current.rows().last().map_or(0, |row| row.bytes.end),
            };
            let spot = Spot {
                block: at.block,
                offset: edge,
            };
            ((spot, Affinity::Downstream), false)
        }
    }
}

/// The move to another row, or the caret's block layout when there is no
/// row to go to.
fn vertical_step(
    at: Spot,
    affinity: Affinity,
    goal_x: Pixels,
    dir: Dir,
    blocks: Range<usize>,
    layout: &mut dyn FnMut(usize) -> Rc<BlockLayout>,
) -> Result<(Spot, Affinity), Rc<BlockLayout>> {
    let current = layout(at.block);
    let row = current.row_of(at.offset, affinity);
    // In a table the row above or below is the line above or below in the
    // caret's column.
    let x = |layout: &BlockLayout| goal_x - layout.style.inset;
    let step = current.row_step(row, dir == Dir::Forward, x(&current));
    let target = match dir {
        _ if step.is_some() => step.map(|row| (at.block, current.clone(), row)),
        Dir::Back if at.block > blocks.start => {
            let above = layout(at.block - 1);
            let last = above.edge_row(true, x(&above));
            Some((at.block - 1, above, last))
        }
        Dir::Forward if at.block + 1 < blocks.end => {
            let below = layout(at.block + 1);
            let first = below.edge_row(false, x(&below));
            Some((at.block + 1, below, first))
        }
        _ => None,
    };
    match target {
        Some((block, layout, row)) => {
            let (offset, affinity) = layout.offset_at(row, goal_x - layout.style.inset);
            Ok((Spot { block, offset }, affinity))
        }
        None => Err(current),
    }
}

/// The start or end of the caret's visual row. End stays on the row it
/// ends, even when that row wraps.
pub fn row_edge(
    layout: &BlockLayout,
    offset: u32,
    affinity: Affinity,
    dir: Dir,
) -> (u32, Affinity) {
    let ix = layout.row_of(offset, affinity);
    let row = &layout.rows()[ix];
    match dir {
        Dir::Back => (row.bytes.start, Affinity::Downstream),
        Dir::Forward => {
            let wraps = layout
                .rows()
                .get(ix + 1)
                .is_some_and(|next| next.line == row.line);
            let affinity = if wraps {
                Affinity::Upstream
            } else {
                Affinity::Downstream
            };
            (row.bytes.end, affinity)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::layout::{BlockStyle, Row};
    use flumen_model::{
        BlockKind, Edit, InsertBy, Layout, Library, MarkSet, Page, Selected, Selection, Snapshot,
        Timestamp, UiState,
    };
    use gpui::px;

    /// A document with the given block texts, built through `Library` the
    /// way typing and Enter would build it.
    fn document(texts: &[&str]) -> Document {
        let mut library = Library::open(
            Snapshot {
                spaces: vec![],
                ui: UiState::new(Page::Spaces, None),
                open_document: None,
                ..Snapshot::default()
            },
            Vec::<Vec<flumen_model::Change>>::new(),
            Timestamp::from_millis(0),
        );
        let space = library.create_space(Layout::Pages, Timestamp::from_millis(1));
        for (n, text) in texts.iter().enumerate() {
            let doc = library.shown(space).unwrap();
            let end = doc.end().unwrap();
            let range = doc.range(end, end).unwrap();
            let edit = if n == 0 {
                Edit::Insert {
                    range,
                    text: (*text).into(),
                    marks: MarkSet::EMPTY,
                    by: InsertBy::Paste,
                }
            } else {
                Edit::Insert {
                    range,
                    text: format!("\n{text}"),
                    marks: MarkSet::EMPTY,
                    by: InsertBy::Paste,
                }
            };
            library.edit(
                space,
                Selection::caret(end).into(),
                edit,
                Timestamp::from_millis(2),
            );
        }
        library.shown(space).unwrap().clone()
    }

    /// A canvas with one box per text, each pasted so a line break makes a
    /// second block in the same box.
    fn canvas(boxes: &[&str]) -> Document {
        let mut library = Library::open(
            Snapshot {
                spaces: vec![],
                ui: UiState::new(Page::Spaces, None),
                open_document: None,
                ..Snapshot::default()
            },
            Vec::<Vec<flumen_model::Change>>::new(),
            Timestamp::from_millis(0),
        );
        let space = library.create_space(Layout::Canvas, Timestamp::from_millis(1));
        for (n, text) in boxes.iter().enumerate() {
            let edit = Edit::AddBox {
                origin: [0., 100. * n as f32],
                text: (*text).into(),
                kind: flumen_model::BlockKind::Paragraph,
                marks: MarkSet::EMPTY,
                by: InsertBy::Paste,
            };
            library
                .edit(space, Selected::Nothing, edit, Timestamp::from_millis(2))
                .unwrap();
        }
        library.shown(space).unwrap().clone()
    }

    fn at(doc: &Document, block: usize, offset: u32) -> Point {
        Point {
            block: doc.get(block).unwrap().id(),
            offset,
        }
    }

    fn where_is(doc: &Document, point: Point) -> (usize, u32) {
        (doc.index_of(point.block).unwrap(), point.offset)
    }

    #[test]
    fn the_caret_steps_over_a_folded_callout_body() {
        let doc = document(&["Title", "Body", "after"]);
        let callout = flumen_model::Callout::new(flumen_model::CalloutLook::Tip).with_folded(true);
        let ids: Vec<_> = doc.iter().map(|(b, _)| b.id()).collect();
        let title_end = Point {
            block: ids[0],
            offset: 5,
        };
        let shown = flumen_model::Block::from_stored(
            ids[0],
            doc.space(),
            None,
            doc.get(0).unwrap().order().clone(),
            BlockKind::Callout(callout),
            "Title
Body"
                .into(),
            flumen_model::Marks::plain(10),
            None,
        )
        .unwrap();
        assert_eq!(shown_len(&shown), 5, "only the title shows");
        let folded = flumen_model::Document::pages(
            doc.space(),
            vec![shown, doc.get(2).unwrap().clone()],
            vec![],
        )
        .unwrap();
        let after = Point {
            block: ids[2],
            offset: 0,
        };
        assert_eq!(
            horizontal(&folded, title_end, Dir::Forward, Unit::Grapheme),
            after
        );
        assert_eq!(
            horizontal(&folded, after, Dir::Back, Unit::Grapheme),
            title_end
        );
        assert_eq!(
            horizontal(&folded, title_end, Dir::Forward, Unit::Word),
            after
        );
        let in_body = Point {
            block: ids[0],
            offset: 10,
        };
        assert_eq!(
            shown_point(&folded, in_body),
            title_end,
            "a caret placed in the hidden body goes to the title's end"
        );
        let selection = shown_selection(
            &folded,
            flumen_model::Selection {
                anchor: after,
                head: in_body,
            },
        );
        assert_eq!((selection.anchor, selection.head), (after, title_end));
        assert_eq!(shown_point(&folded, after), after, "other carets stay");
    }

    #[test]
    fn graphemes_step_over_clusters_and_cross_blocks() {
        let doc = document(&["añ😀b", "x"]);
        let step = |block, offset, dir| {
            where_is(
                &doc,
                horizontal(&doc, at(&doc, block, offset), dir, Unit::Grapheme),
            )
        };
        assert_eq!(step(0, 1, Dir::Forward), (0, 3), "ñ is two bytes");
        assert_eq!(step(0, 3, Dir::Forward), (0, 7), "the emoji is four bytes");
        assert_eq!(step(0, 7, Dir::Back), (0, 3));
        assert_eq!(step(0, 8, Dir::Forward), (1, 0), "into the next block");
        assert_eq!(step(1, 0, Dir::Back), (0, 8), "into the previous block");
        assert_eq!(step(1, 1, Dir::Forward), (1, 1), "the document end");
        assert_eq!(step(0, 0, Dir::Back), (0, 0), "the document start");
    }

    #[test]
    fn words_skip_spaces_and_stop_at_block_edges() {
        let doc = document(&["hello big world", "next"]);
        let step = |block, offset, dir| {
            where_is(
                &doc,
                horizontal(&doc, at(&doc, block, offset), dir, Unit::Word),
            )
        };
        assert_eq!(step(0, 0, Dir::Forward), (0, 5));
        assert_eq!(
            step(0, 5, Dir::Forward),
            (0, 9),
            "over the space to the end of big"
        );
        assert_eq!(step(0, 11, Dir::Back), (0, 10), "to the start of world");
        assert_eq!(step(0, 10, Dir::Back), (0, 6));
        assert_eq!(step(0, 15, Dir::Forward), (1, 0));
        assert_eq!(step(1, 0, Dir::Back), (0, 15));
    }

    #[test]
    fn steps_cross_blocks_inside_a_text_box_and_stop_at_its_edge() {
        let doc = canvas(&[
            "ab
cd", "ef",
        ]);
        let step = |block, offset, dir, unit| {
            where_is(&doc, horizontal(&doc, at(&doc, block, offset), dir, unit))
        };
        assert_eq!(
            step(0, 2, Dir::Forward, Unit::Grapheme),
            (1, 0),
            "into the box's next block"
        );
        assert_eq!(
            step(1, 2, Dir::Forward, Unit::Grapheme),
            (1, 2),
            "the box's end"
        );
        assert_eq!(step(1, 2, Dir::Forward, Unit::Word), (1, 2));
        assert_eq!(
            step(2, 0, Dir::Back, Unit::Grapheme),
            (2, 0),
            "the next box's start"
        );
        assert_eq!(step(2, 0, Dir::Back, Unit::Word), (2, 0));
        assert_eq!(
            delete_range(&doc, at(&doc, 1, 2), Dir::Forward, Unit::Grapheme),
            None,
            "Delete at a box's end"
        );
    }

    #[test]
    fn delete_ranges_follow_the_motion() {
        let doc = document(&["ab", "cd"]);
        let range = |block, offset, dir, unit| {
            delete_range(&doc, at(&doc, block, offset), dir, unit)
                .map(|r| (where_is(&doc, r.start()), where_is(&doc, r.end())))
        };
        assert_eq!(
            range(0, 2, Dir::Back, Unit::Grapheme),
            Some(((0, 1), (0, 2)))
        );
        assert_eq!(
            range(1, 0, Dir::Back, Unit::Grapheme),
            None,
            "a block start has its own edit"
        );
        assert_eq!(
            range(0, 2, Dir::Forward, Unit::Grapheme),
            Some(((0, 2), (1, 0))),
            "Delete at a block end joins the next block"
        );
        assert_eq!(
            range(1, 2, Dir::Forward, Unit::Grapheme),
            None,
            "the document end"
        );
        assert_eq!(range(1, 2, Dir::Back, Unit::Word), Some(((1, 0), (1, 2))));
    }

    #[test]
    fn a_double_click_takes_the_word_or_the_spaces() {
        assert_eq!(word_at("hello  world", 2), (0, 5));
        assert_eq!(word_at("hello  world", 6), (5, 7), "the spaces between");
        assert_eq!(word_at("hello  world", 12), (7, 12), "at the end");
        assert_eq!(word_at("", 0), (0, 0));
    }

    fn rows(lines: &[(usize, u32, u32)]) -> Rc<BlockLayout> {
        Rc::new(BlockLayout::from_rows(
            lines
                .iter()
                .map(|&(line, start, end)| Row {
                    line,
                    bytes: start..end,
                    stops: (start..=end)
                        .map(|b| (b, px(10. * (b - start) as f32)))
                        .collect(),
                    cells: vec![],
                })
                .collect(),
            BlockStyle::of(BlockKind::Paragraph),
        ))
    }

    #[test]
    fn up_and_down_keep_the_goal_on_screen_across_a_list_inset() {
        let paragraph = rows(&[(0, 0, 9)]);
        let bullet = Rc::new(BlockLayout::from_rows(
            paragraph.rows().to_vec(),
            BlockStyle::of(BlockKind::Bulleted),
        ));
        let inset = bullet.style.inset;
        let blocks = [paragraph, bullet];
        let mut layout = |ix: usize| blocks[ix].clone();
        let (spot, _) = vertical(
            Spot {
                block: 0,
                offset: 5,
            },
            Affinity::Downstream,
            px(50.),
            Dir::Forward,
            0..2,
            &mut layout,
        );
        let expected = ((px(50.) - inset) / px(10.)).round() as u32;
        assert_eq!(
            spot,
            Spot {
                block: 1,
                offset: expected
            },
            "the caret keeps its x on screen, so it lands left of the bullet text's x 50"
        );
    }

    #[test]
    fn up_and_down_move_by_row_and_keep_the_goal() {
        let blocks = [rows(&[(0, 0, 4), (0, 4, 6)]), rows(&[(0, 0, 9)])];
        let mut shaped = vec![];
        let mut layout = |ix: usize| {
            shaped.push(ix);
            blocks[ix].clone()
        };
        let spot = |block, offset| Spot { block, offset };
        assert_eq!(
            vertical(
                spot(0, 3),
                Affinity::Downstream,
                px(30.),
                Dir::Forward,
                0..2,
                &mut layout
            ),
            (spot(0, 6), Affinity::Downstream),
            "the second row is shorter, so the caret lands at its end"
        );
        assert_eq!(
            vertical(
                spot(0, 6),
                Affinity::Downstream,
                px(30.),
                Dir::Forward,
                0..2,
                &mut layout
            ),
            (spot(1, 3), Affinity::Downstream),
            "the goal x comes back on the next block"
        );
        assert_eq!(
            vertical(
                spot(1, 3),
                Affinity::Downstream,
                px(30.),
                Dir::Back,
                0..2,
                &mut layout
            ),
            (spot(0, 6), Affinity::Downstream),
            "into the previous block's last row"
        );
        assert_eq!(
            vertical(
                spot(0, 4),
                Affinity::Upstream,
                px(40.),
                Dir::Back,
                0..2,
                &mut layout
            ),
            (spot(0, 0), Affinity::Downstream),
            "the first row of the document goes to its start"
        );
        assert_eq!(
            vertical(
                spot(1, 3),
                Affinity::Downstream,
                px(30.),
                Dir::Forward,
                0..2,
                &mut layout
            ),
            (spot(1, 9), Affinity::Downstream),
            "the last row goes to its end"
        );
        assert_eq!(
            shaped,
            vec![0, 0, 1, 1, 0, 0, 1],
            "each move asks for the blocks it reads"
        );
    }

    #[test]
    fn up_and_down_stop_at_the_first_and_last_rows_of_their_blocks() {
        let blocks = [
            rows(&[(0, 0, 9)]),
            rows(&[(0, 0, 4), (0, 4, 9)]),
            rows(&[(0, 0, 9)]),
        ];
        let mut layout = |ix: usize| blocks[ix].clone();
        let spot = |block, offset| Spot { block, offset };
        assert_eq!(
            vertical(
                spot(1, 2),
                Affinity::Downstream,
                px(20.),
                Dir::Back,
                1..2,
                &mut layout
            ),
            (spot(1, 0), Affinity::Downstream),
            "the box's first row goes to its start, not into the block above"
        );
        assert_eq!(
            vertical(
                spot(1, 6),
                Affinity::Downstream,
                px(20.),
                Dir::Forward,
                1..2,
                &mut layout
            ),
            (spot(1, 9), Affinity::Downstream),
            "the box's last row goes to its end"
        );
    }

    #[test]
    fn home_and_end_use_the_visual_row() {
        let layout = rows(&[(0, 0, 4), (0, 4, 6), (1, 7, 9)]);
        assert_eq!(
            row_edge(&layout, 5, Affinity::Downstream, Dir::Back),
            (4, Affinity::Downstream)
        );
        assert_eq!(
            row_edge(&layout, 1, Affinity::Downstream, Dir::Forward),
            (4, Affinity::Upstream)
        );
        assert_eq!(
            row_edge(&layout, 5, Affinity::Downstream, Dir::Forward),
            (6, Affinity::Downstream),
            "a hard line end"
        );
    }
}
