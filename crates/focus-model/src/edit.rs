use std::collections::BTreeSet;

use crate::code_lang::CodeLang;
use crate::connection::{BoxSide, ConnectionChange, Tint};
use crate::document::{
    Block, BlockKind, Cut, Document, HeadingLevel, Point, Selected, Selection, TextRange, Tx,
};
use crate::id::{BlockId, BoxId, ConnectionId, StrokeId};
use crate::image::{Image, ImageFit, ImageWidth};
use crate::ink::{InkAnchor, InkColor, InkWidth, Stroke, check_points};
use crate::marks::{Mark, MarkSet};
use crate::space::Layout;
use crate::textbox::TextBox;

/// One user intent. The view turns geometry, graphemes, and words into
/// explicit ranges. What an intent does to blocks is decided here.
///
/// On Pages an image has one caret position, offset 0, and the caret there
/// is the image's pick. Text never goes into an image or merges out of one.
/// On a canvas no text range reaches into an image's box.
#[derive(Clone, PartialEq, Debug)]
pub enum Edit {
    /// Replaces `range` with `text`. Outside a code block or a card each
    /// `'\n'` starts a new block. On a picked image the text starts a new
    /// paragraph after it.
    Insert {
        range: TextRange,
        text: String,
        marks: MarkSet,
        by: InsertBy,
    },
    /// An empty range on a picked image removes the image. A range from the
    /// end of a line onto the image after it picks the image, except that a
    /// selection to the document's end removes a last image, as any range
    /// does that covers it.
    Delete {
        range: TextRange,
        by: DeleteBy,
    },
    /// Enter, replacing `range` first. On a picked image it starts an empty
    /// paragraph after it, or before it when the image is the first block,
    /// so there is always a way to write above an image.
    Break {
        range: TextRange,
    },
    /// Backspace with the caret at offset 0 of `block`. At the start of the
    /// document or of a text box, it only turns a list item or heading into
    /// a paragraph. On a picked image it removes the image. At the start of
    /// a paragraph after an image it picks the image, and an empty
    /// paragraph goes.
    BackspaceAtStart {
        block: BlockId,
    },
    /// Every block the range touches gets `kind`.
    SetKind {
        range: TextRange,
        kind: BlockKind,
    },
    /// Removes `mark` when every non-code byte in range has it, else adds it.
    ToggleMark {
        range: TextRange,
        mark: Mark,
    },
    ToggleDone {
        block: BlockId,
    },
    /// A pen stroke, with its points relative to `anchor`'s origin. It
    /// paints above every stroke drawn before it.
    AddStroke {
        anchor: InkAnchor,
        width: InkWidth,
        color: InkColor,
        points: Vec<[f32; 2]>,
    },
    /// A new text box on a canvas, whose first text is the first character
    /// typed at a pending click, a paste there, or the start of a
    /// composition. `text` must not be empty once cleaned. Later typing
    /// joins its undo step as typing joins typing.
    AddBox {
        origin: [f32; 2],
        text: String,
        marks: MarkSet,
        by: InsertBy,
    },
    /// The width a box's handle was dragged to, clamped to
    /// `TextBox::MIN_WIDTH..=TextBox::MAX_WIDTH`. An image box is clamped to
    /// `ImageWidth::MIN..=ImageWidth::MAX`, and the ink on its image scales
    /// with it.
    ResizeBox {
        id: BoxId,
        width: f32,
    },
    /// Stored image files, as one undo step. On Pages they replace the
    /// range and land as `land_images` says. On a canvas each gets a box of
    /// its own at its origin, above every box, and the new boxes are picked.
    AddImages {
        images: Vec<NewImage>,
        at: ImageAt,
    },
    /// A Pages image's corner dragged to `width`, which the view has kept
    /// within the column and the sheet. Ink on the image scales with it.
    ResizeImage {
        block: BlockId,
        width: f32,
    },
    /// The eraser or a lasso's `Delete`.
    RemoveStrokes {
        ids: Vec<StrokeId>,
    },
    /// A lasso move: each stroke gets a new anchor and new points.
    ReplaceStrokes {
        strokes: Vec<StrokePlacement>,
    },
    /// The partial eraser: each cut stroke goes, and its pieces take its
    /// place as new strokes with its anchor, width, colour, and seq.
    CutStrokes {
        cuts: Vec<StrokeCut>,
    },
    /// `Delete` on picked boxes and strokes: removes them all in one step.
    /// Deleting text never deletes ink, so every stroke anchored in a
    /// removed box that isn't picked itself becomes a `Canvas` stroke.
    /// `kept` gives each such stroke, and no other, the origin it resolves
    /// to now, which only the view knows.
    RemoveObjects {
        boxes: Vec<BoxId>,
        strokes: Vec<StrokeId>,
        kept: Vec<StrokeOrigin>,
    },
    /// A drag of picked boxes and strokes, as one transform: everything
    /// picked moves by `by` exactly once. A picked box moves its origin,
    /// and a picked stroke on its text rides along unchanged. A picked
    /// `Canvas` stroke moves its origin. Any other picked stroke is on text
    /// that stays, so the view anchors it again by the pen-lift rule against
    /// the boxes at their new places, and `placed` gives exactly those
    /// strokes their new anchors and points.
    MoveObjects {
        by: [f32; 2],
        boxes: Vec<BoxId>,
        strokes: Vec<StrokeId>,
        placed: Vec<StrokePlacement>,
    },
    /// The caret left a box whose text is empty, so the box goes. Its ink
    /// is pinned as `RemoveObjects` pins it, and `kept` must name every
    /// stroke in it. The removal joins the undo step that emptied the box
    /// while that step is the latest, and is a step of its own otherwise.
    RemoveEmptyBox {
        id: BoxId,
        kept: Vec<StrokeOrigin>,
    },
    /// Joins two different boxes of a canvas, leaving and entering at the
    /// given sides, and picks the new connection.
    AddConnection {
        from: (BoxId, BoxSide),
        to: (BoxId, BoxSide),
    },
    /// Sets a connection's colour, arrowheads, or label.
    ChangeConnection {
        id: ConnectionId,
        change: ConnectionChange,
    },
    RemoveConnection {
        id: ConnectionId,
    },
    /// Gives a box a border in a colour, or takes it away.
    SetBorder {
        id: BoxId,
        border: Option<Tint>,
    },
}

/// An image file already stored, and the width it shows at: its own on
/// Pages, its box's on a canvas.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct NewImage {
    pub image: Image,
    pub width: f32,
}

#[derive(Clone, PartialEq, Debug)]
pub enum ImageAt {
    /// Pages: the range the images replace.
    Text(TextRange),
    /// A canvas: the top-left corner of each image's box, one per image.
    Canvas(Vec<[f32; 2]>),
}

/// Where a stroke's anchor resolves on the canvas, in canvas units.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct StrokeOrigin {
    pub id: StrokeId,
    pub origin: [f32; 2],
}

/// What is left of a stroke the eraser passed over, each piece with its
/// points relative to the stroke's anchor's origin. No pieces erases it
/// whole.
#[derive(Clone, PartialEq, Debug)]
pub struct StrokeCut {
    pub id: StrokeId,
    pub pieces: Vec<Vec<[f32; 2]>>,
}

/// Where a moved stroke now sits, in the form `Edit::AddStroke` takes.
#[derive(Clone, PartialEq, Debug)]
pub struct StrokePlacement {
    pub id: StrokeId,
    pub anchor: InkAnchor,
    pub points: Vec<[f32; 2]>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InsertBy {
    Typing,
    /// Starts an IME composition.
    Composition,
    /// Replaces the composition in progress: the next reading, a conversion,
    /// the commit, or a cancel. It joins the composition's undo step however
    /// long the person took to pick a candidate.
    CompositionUpdate,
    Paste,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeleteBy {
    Char,
    Word,
    Selection,
}

impl Edit {
    /// How many UTF-16 units `text` takes in `Document::to_utf16` once an
    /// `Insert` places it, so the text begins that far before the caret the
    /// edit returns. A `'\n'` is one unit whether it starts a block or stays
    /// in a code block, and the characters `Insert` drops take none.
    pub fn placed_utf16_len(text: &str) -> usize {
        clean(text).encode_utf16().count()
    }

    /// Re-checks every position against `doc`, and every stroke's points.
    /// `None` when a position or stroke is gone, a range crosses a text
    /// box's edge or is in an image's box, the points are empty or not
    /// finite, or an anchor doesn't fit the layout.
    pub(crate) fn validated(self, doc: &Document) -> Option<Edit> {
        let in_image_box = |id: BlockId| {
            doc.block(id).is_some_and(|b| {
                matches!(
                    b.kind(),
                    BlockKind::Image {
                        fit: ImageFit::Box,
                        ..
                    }
                )
            })
        };
        let range = |r: TextRange| {
            let r = doc.range(r.start(), r.end())?;
            let textbox = |p: Point| doc.block(p.block).map(|b| b.textbox());
            (textbox(r.start()) == textbox(r.end()) && !in_image_box(r.start().block)).then_some(r)
        };
        let block = |id: BlockId| doc.block(id).map(|_| id);
        let stroke = |id: StrokeId| doc.stroke(id).map(|_| id);
        let textbox = |id: BoxId| doc.textbox(id).map(|_| id);
        let points = |points: Vec<[f32; 2]>| check_points(&points).ok().map(|()| points);
        let finite = |v: &[f32]| v.iter().all(|v| v.is_finite());
        Some(match self {
            Edit::Insert {
                range: r,
                text,
                marks,
                by,
            } => Edit::Insert {
                range: range(r)?,
                text,
                marks,
                by,
            },
            Edit::Delete { range: r, by } => Edit::Delete {
                range: range(r)?,
                by,
            },
            Edit::Break { range: r } => Edit::Break { range: range(r)? },
            Edit::BackspaceAtStart { block: b } => Edit::BackspaceAtStart {
                block: block(b).filter(|b| !in_image_box(*b))?,
            },
            Edit::SetKind { range: r, kind } => Edit::SetKind {
                range: range(r)?,
                kind: (!kind.is_image()).then_some(kind)?,
            },
            Edit::ToggleMark { range: r, mark } => Edit::ToggleMark {
                range: range(r)?,
                mark,
            },
            Edit::ToggleDone { block: b } => Edit::ToggleDone { block: block(b)? },
            Edit::AddStroke {
                anchor,
                width,
                color,
                points: p,
            } => Edit::AddStroke {
                anchor: doc.clamp_anchor(anchor)?,
                width,
                color,
                points: points(p)?,
            },
            Edit::AddBox {
                origin,
                text,
                marks,
                by,
            } => {
                let fits = doc.layout() == Layout::Canvas
                    && finite(&origin)
                    && by != InsertBy::CompositionUpdate
                    && !clean(&text).is_empty();
                fits.then_some(Edit::AddBox {
                    origin,
                    text,
                    marks,
                    by,
                })?
            }
            Edit::AddConnection { from, to } => {
                textbox(from.0)?;
                textbox(to.0)?;
                let fits = doc.layout() == Layout::Canvas && from.0 != to.0;
                fits.then_some(Edit::AddConnection { from, to })?
            }
            Edit::ChangeConnection { id, change } => {
                doc.connection(id)?;
                Edit::ChangeConnection { id, change }
            }
            Edit::RemoveConnection { id } => {
                doc.connection(id)?;
                Edit::RemoveConnection { id }
            }
            Edit::SetBorder { id, border } => Edit::SetBorder {
                id: textbox(id)?,
                border,
            },
            Edit::ResizeBox { id, width } => Edit::ResizeBox {
                id: textbox(id)?,
                width: finite(&[width]).then_some(width)?,
            },
            Edit::AddImages { images, at } => {
                let at = match (doc.layout(), at) {
                    (Layout::Pages, ImageAt::Text(r)) => ImageAt::Text(range(r)?),
                    (Layout::Canvas, ImageAt::Canvas(origins))
                        if origins.len() == images.len() && origins.iter().all(|o| finite(o)) =>
                    {
                        ImageAt::Canvas(origins)
                    }
                    _ => return None,
                };
                let fits = !images.is_empty() && images.iter().all(|new| new.width.is_finite());
                fits.then_some(Edit::AddImages { images, at })?
            }
            Edit::ResizeImage { block: b, width } => {
                let own = doc.block(b).is_some_and(|b| {
                    matches!(
                        b.kind(),
                        BlockKind::Image {
                            fit: ImageFit::Own(_),
                            ..
                        }
                    )
                });
                (own && width.is_finite()).then_some(Edit::ResizeImage { block: b, width })?
            }
            Edit::RemoveObjects {
                boxes,
                strokes,
                kept,
            } => {
                let boxes: Vec<BoxId> = boxes.into_iter().map(textbox).collect::<Option<_>>()?;
                let strokes: Vec<StrokeId> =
                    strokes.into_iter().map(stroke).collect::<Option<_>>()?;
                let picked: BTreeSet<StrokeId> = strokes.iter().copied().collect();
                let survivors = boxes
                    .iter()
                    .flat_map(|id| doc.strokes_in_box(*id))
                    .map(Stroke::id)
                    .filter(|id| !picked.contains(id))
                    .collect();
                let named: BTreeSet<StrokeId> = kept.iter().map(|k| k.id).collect();
                let exact = named.len() == kept.len()
                    && named == survivors
                    && kept.iter().all(|k| finite(&k.origin));
                exact.then_some(Edit::RemoveObjects {
                    boxes,
                    strokes,
                    kept,
                })?
            }
            Edit::RemoveEmptyBox { id, kept } => {
                let empty = doc
                    .box_blocks(id)?
                    .all(|ix| doc.get(ix).is_some_and(Block::is_blank));
                let inked: BTreeSet<StrokeId> = doc.strokes_in_box(id).map(Stroke::id).collect();
                let named: BTreeSet<StrokeId> = kept.iter().map(|k| k.id).collect();
                let exact = named.len() == kept.len()
                    && named == inked
                    && kept.iter().all(|k| finite(&k.origin));
                (empty && exact).then_some(Edit::RemoveEmptyBox { id, kept })?
            }
            Edit::MoveObjects {
                by,
                boxes,
                strokes,
                placed,
            } => {
                // Each picked thing moves once, however often it is named.
                let boxes: BTreeSet<BoxId> = boxes.into_iter().collect();
                let strokes: BTreeSet<StrokeId> = strokes.into_iter().collect();
                let boxes: Vec<BoxId> = boxes.into_iter().map(textbox).collect::<Option<_>>()?;
                let strokes: Vec<StrokeId> =
                    strokes.into_iter().map(stroke).collect::<Option<_>>()?;
                let moved: BTreeSet<BoxId> = boxes.iter().copied().collect();
                let mut origins: Vec<[f32; 2]> = boxes
                    .iter()
                    .filter_map(|id| doc.textbox(*id))
                    .map(TextBox::origin)
                    .collect();
                let mut reanchored = BTreeSet::new();
                for id in &strokes {
                    match doc.stroke(*id)?.anchor() {
                        InkAnchor::Canvas { origin } => origins.push(origin),
                        anchor => {
                            let block = anchor.point()?.block;
                            let rides = doc
                                .block(block)?
                                .textbox()
                                .is_some_and(|b| moved.contains(&b));
                            if !rides {
                                reanchored.insert(*id);
                            }
                        }
                    }
                }
                let placed: Vec<StrokePlacement> = placed
                    .into_iter()
                    .map(|p| {
                        Some(StrokePlacement {
                            id: stroke(p.id)?,
                            anchor: doc.clamp_anchor(p.anchor)?,
                            points: points(p.points)?,
                        })
                    })
                    .collect::<Option<_>>()?;
                let named: BTreeSet<StrokeId> = placed.iter().map(|p| p.id).collect();
                let exact = named.len() == placed.len()
                    && named == reanchored
                    && finite(&by)
                    && origins.iter().all(|o| finite(&offset(*o, by)));
                exact.then_some(Edit::MoveObjects {
                    by,
                    boxes,
                    strokes,
                    placed,
                })?
            }
            Edit::RemoveStrokes { ids } => Edit::RemoveStrokes {
                ids: ids.into_iter().map(stroke).collect::<Option<_>>()?,
            },
            Edit::ReplaceStrokes { strokes } => Edit::ReplaceStrokes {
                strokes: strokes
                    .into_iter()
                    .map(|placed| {
                        Some(StrokePlacement {
                            id: stroke(placed.id)?,
                            anchor: doc.clamp_anchor(placed.anchor)?,
                            points: points(placed.points)?,
                        })
                    })
                    .collect::<Option<_>>()?,
            },
            Edit::CutStrokes { cuts } => {
                // A stroke removed since the drag began has nothing to cut,
                // and a stroke is cut once.
                let mut seen = BTreeSet::new();
                let cuts = cuts
                    .into_iter()
                    .filter(|cut| doc.stroke(cut.id).is_some() && seen.insert(cut.id))
                    .map(|cut| {
                        let pieces = cut.pieces.into_iter().map(points).collect::<Option<_>>()?;
                        Some(StrokeCut { id: cut.id, pieces })
                    })
                    .collect::<Option<_>>()?;
                Edit::CutStrokes { cuts }
            }
        })
    }
}

/// What an applied edit tells history and the caller.
pub(crate) struct Applied {
    pub(crate) selected: Selected,
    pub(crate) class: Class,
}

/// How an edit groups into undo steps.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Class {
    Typing {
        starts_blank: bool,
        ends_blank: bool,
    },
    Composition,
    CompositionUpdate,
    DeleteChar,
    /// Joins the latest step when that step emptied the box.
    EmptyBoxRemoval(BoxId),
    Standalone,
}

/// Applies one validated edit. The caller learns from `Tx::finish` whether
/// anything changed. A text edit needs a text selection and is `None`
/// without one, before it changes anything. Other edits work with any.
pub(crate) fn apply(tx: &mut Tx, at: &Selected, edit: &Edit) -> Option<Applied> {
    let standalone = |selected: Selected| Applied {
        selected,
        class: Class::Standalone,
    };
    let caret = |point| Selected::Text(Selection::caret(point));
    Some(match edit {
        Edit::Insert {
            range,
            text,
            marks,
            by,
        } => {
            at.text()?;
            let text = clean(text);
            let start = delete(tx, *range);
            let end = place_text(tx, start, &text, *marks);
            Applied {
                selected: caret(end),
                class: inserted(*by, &text),
            }
        }
        Edit::AddBox {
            origin,
            text,
            marks,
            by,
        } => {
            let text = clean(text);
            let ix = tx.add_box(*origin);
            let start = Point {
                block: tx.block(ix).id(),
                offset: 0,
            };
            let end = place_text(tx, start, &text, *marks);
            Applied {
                selected: caret(end),
                class: inserted(*by, &text),
            }
        }
        Edit::ResizeBox { id, width } => {
            tx.resize_box(*id, *width);
            standalone(at.clone())
        }
        Edit::AddConnection { from, to } => {
            standalone(Selected::Connection(tx.add_connection(*from, *to)))
        }
        Edit::ChangeConnection { id, change } => {
            tx.change_connection(*id, change);
            standalone(Selected::Connection(*id))
        }
        Edit::RemoveConnection { id } => {
            tx.remove_connection(*id);
            standalone(Selected::Nothing)
        }
        Edit::SetBorder { id, border } => {
            tx.set_border(*id, *border);
            standalone(at.clone())
        }
        Edit::AddImages {
            images,
            at: ImageAt::Text(range),
        } => {
            at.text()?;
            let start = delete(tx, *range);
            standalone(land_images(tx, start, images))
        }
        Edit::AddImages {
            images,
            at: ImageAt::Canvas(origins),
        } => {
            let boxes = images
                .iter()
                .zip(origins)
                .map(|(new, origin)| tx.add_image_box(*origin, new.image, new.width))
                .collect();
            standalone(Selected::Objects {
                boxes,
                strokes: BTreeSet::new(),
            })
        }
        Edit::ResizeImage { block, width } => {
            let ix = tx.ix(*block);
            tx.resize_image(ix, ImageWidth::clamped(*width).expect(FINITE));
            standalone(caret(Point {
                block: *block,
                offset: 0,
            }))
        }
        Edit::Delete { range, by } => {
            at.text()?;
            let ix = tx.ix(range.start().block);
            if range.is_empty() && tx.block(ix).kind().is_image() {
                return Some(standalone(caret(remove_picked(tx, ix))));
            }
            let covers_end = tx.document().end() == Some(range.end());
            if stops_at_image(tx, *range) && (*by != DeleteBy::Selection || !covers_end) {
                return Some(standalone(caret(range.end())));
            }
            let selected = caret(delete(tx, *range));
            let one_block = range.start().block == range.end().block;
            Applied {
                selected,
                class: if *by == DeleteBy::Char && one_block {
                    Class::DeleteChar
                } else {
                    Class::Standalone
                },
            }
        }
        Edit::Break { range } => {
            at.text()?;
            standalone(caret(enter(tx, *range)))
        }
        Edit::BackspaceAtStart { block } => {
            at.text()?;
            let ix = tx.ix(*block);
            let first_in_box = ix == 0 || tx.block(ix - 1).textbox() != tx.block(ix).textbox();
            let after_image = !first_in_box && tx.block(ix - 1).kind().is_image();
            standalone(match tx.block(ix).kind() {
                BlockKind::Image { .. } => caret(remove_picked(tx, ix)),
                BlockKind::Paragraph if first_in_box => at.clone(),
                BlockKind::Paragraph if after_image => {
                    let image = Point {
                        block: tx.block(ix - 1).id(),
                        offset: 0,
                    };
                    if tx.block(ix).is_blank() {
                        tx.remove_blocks(ix..ix + 1);
                    }
                    caret(image)
                }
                BlockKind::Paragraph => caret(merge(tx, ix - 1)),
                _ => {
                    set_kind(tx, ix, BlockKind::Paragraph, &mut []);
                    caret(Point {
                        block: *block,
                        offset: 0,
                    })
                }
            })
        }
        Edit::SetKind { range, kind } => {
            let at = at.text()?;
            let first = tx.ix(range.start().block);
            let last = tx.ix(range.end().block);
            let ids: Vec<BlockId> = (first..=last).map(|ix| tx.block(ix).id()).collect();
            let mut points = [at.anchor, at.head];
            for id in ids {
                let ix = tx.ix(id);
                if tx.block(ix).kind().is_image()
                    || matches!(
                        (*kind, tx.block(ix).kind()),
                        (BlockKind::Check { .. }, BlockKind::Check { .. })
                    )
                {
                    continue;
                }
                set_kind(tx, ix, *kind, &mut points);
            }
            standalone(Selected::Text(Selection {
                anchor: points[0],
                head: points[1],
            }))
        }
        Edit::ToggleMark { range, mark } => {
            at.text()?;
            toggle_mark(tx, *range, *mark);
            standalone(at.clone())
        }
        Edit::ToggleDone { block } => {
            at.text()?;
            let ix = tx.ix(*block);
            if let BlockKind::Check { done } = tx.block(ix).kind() {
                tx.set_kind(ix, BlockKind::Check { done: !done });
            }
            standalone(at.clone())
        }
        Edit::AddStroke {
            anchor,
            width,
            color,
            points,
        } => {
            tx.add_stroke(*anchor, *width, *color, points.clone());
            standalone(at.clone())
        }
        Edit::RemoveStrokes { ids } => {
            for id in ids {
                tx.remove_stroke(*id);
            }
            standalone(at.clone())
        }
        Edit::ReplaceStrokes { strokes } => {
            for placed in strokes {
                tx.place_stroke(placed.id, placed.anchor, placed.points.clone());
            }
            standalone(at.clone())
        }
        Edit::CutStrokes { cuts } => {
            for StrokeCut { id, pieces } in cuts {
                let Some(stroke) = tx.remove_stroke(*id) else {
                    continue;
                };
                for piece in pieces {
                    tx.add_stroke_at(
                        stroke.seq(),
                        stroke.anchor(),
                        stroke.width(),
                        stroke.color(),
                        piece.clone(),
                    );
                }
            }
            standalone(at.clone())
        }
        Edit::RemoveObjects {
            boxes,
            strokes,
            kept,
        } => {
            for id in strokes {
                tx.remove_stroke(*id);
            }
            for StrokeOrigin { id, origin } in kept {
                tx.pin_to_canvas(*id, *origin);
            }
            for id in boxes {
                tx.remove_box(*id);
            }
            standalone(Selected::Nothing)
        }
        Edit::RemoveEmptyBox { id, kept } => {
            for StrokeOrigin { id, origin } in kept {
                tx.pin_to_canvas(*id, *origin);
            }
            tx.remove_box(*id);
            Applied {
                selected: at.clone(),
                class: Class::EmptyBoxRemoval(*id),
            }
        }
        Edit::MoveObjects {
            by,
            boxes,
            strokes,
            placed,
        } => {
            for id in boxes {
                if let Some(origin) = tx.document().textbox(*id).map(TextBox::origin) {
                    tx.move_box(*id, offset(origin, *by));
                }
            }
            for id in strokes {
                if let Some(InkAnchor::Canvas { origin }) =
                    tx.document().stroke(*id).map(Stroke::anchor)
                {
                    tx.pin_to_canvas(*id, offset(origin, *by));
                }
            }
            for p in placed {
                tx.place_stroke(p.id, p.anchor, p.points.clone());
            }
            standalone(Selected::Objects {
                boxes: boxes.iter().copied().collect(),
                strokes: strokes.iter().copied().collect(),
            })
        }
    })
}

fn offset(origin: [f32; 2], by: [f32; 2]) -> [f32; 2] {
    [origin[0] + by[0], origin[1] + by[1]]
}

/// How inserted text groups into undo steps.
fn inserted(by: InsertBy, text: &str) -> Class {
    match by {
        InsertBy::Typing => Class::Typing {
            starts_blank: text.starts_with(char::is_whitespace),
            ends_blank: text.ends_with(char::is_whitespace),
        },
        InsertBy::Composition => Class::Composition,
        InsertBy::CompositionUpdate => Class::CompositionUpdate,
        InsertBy::Paste => Class::Standalone,
    }
}

/// `"\r\n"` and `'\r'` become `'\n'`, and other control characters except
/// `'\t'` are dropped.
fn clean(text: &str) -> String {
    text.replace("\r\n", "\n")
        .chars()
        .filter_map(|c| match c {
            '\r' => Some('\n'),
            '\n' | '\t' => Some(c),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// The kind Enter gives the next block.
fn continued(kind: BlockKind) -> BlockKind {
    match kind {
        BlockKind::Bulleted | BlockKind::Numbered => kind,
        BlockKind::Check { .. } => BlockKind::Check { done: false },
        BlockKind::Paragraph
        | BlockKind::Heading(_)
        | BlockKind::Code(_)
        | BlockKind::Card
        | BlockKind::Image { .. } => BlockKind::Paragraph,
    }
}

const FINITE: &str = "a validated width is finite";

/// Removes `range` and returns where the caret goes, which is where the
/// range started. A range covers an image when it starts at or before it
/// and ends after it, and the document's end counts as after its last
/// block, so a select-all covers a last image while a range ending on any
/// other image stops before it. A covered image goes whole, with its ink
/// moved as `Tx::remove_blocks` moves it. Text never merges into or out of
/// an image, so the text removed runs from the first text block in the
/// range to the last. A range of images alone leaves the caret on the
/// image it ends on, which picks it, or where they were when it covers
/// them all.
fn delete(tx: &mut Tx, range: TextRange) -> Point {
    let (start, end) = (range.start(), range.end());
    if start == end {
        return start;
    }
    let (first, last) = (tx.ix(start.block), tx.ix(end.block));
    let through = if tx.document().end() == Some(end) {
        last + 1
    } else {
        last
    };
    let image = |ix: usize| tx.block(ix).kind().is_image();
    let covered: Vec<BlockId> = (first..through)
        .filter(|ix| image(*ix))
        .map(|ix| tx.block(ix).id())
        .collect();
    let texts: Vec<usize> = (first..=last).filter(|ix| !image(*ix)).collect();
    let from = texts.first().map(|&ix| {
        let offset = if ix == first { start.offset } else { 0 };
        Point {
            block: tx.block(ix).id(),
            offset,
        }
    });
    let to = texts.last().map(|&ix| {
        let offset = if ix == last {
            end.offset
        } else {
            tx.block(ix).len()
        };
        Point {
            block: tx.block(ix).id(),
            offset,
        }
    });
    for id in covered {
        let ix = tx.ix(id);
        tx.remove_blocks(ix..ix + 1);
    }
    if let (Some(from), Some(to)) = (from, to) {
        delete_text(tx, from, to);
    }
    match from {
        Some(from) => from,
        None if through > last => landing(tx, first),
        None => end,
    }
}

fn stops_at_image(tx: &Tx, range: TextRange) -> bool {
    let (start, end) = (range.start(), range.end());
    let first = tx.ix(start.block);
    tx.ix(end.block) == first + 1
        && !tx.block(first).kind().is_image()
        && tx.block(first + 1).kind().is_image()
        && start.offset == tx.block(first).len()
}

/// Removes the text from `start` to `end`, with only text blocks from the
/// one to the other. Across blocks, the first keeps its id and kind and
/// takes the last one's tail. Ink in the removed text, removed blocks
/// included, lands at `start`.
fn delete_text(tx: &mut Tx, start: Point, end: Point) {
    if start == end {
        return;
    }
    let first = tx.ix(start.block);
    let last = tx.ix(end.block);
    if first == last {
        tx.remove_text(first, start.offset..end.offset);
        return;
    }
    tx.remove_text(last, 0..end.offset);
    let len = tx.block(first).len();
    tx.remove_text(first, start.offset..len);
    for ix in (first + 1..last).rev() {
        let len = tx.block(ix).len();
        tx.remove_text(ix, 0..len);
        let emptied = tx.remove(ix);
        tx.append(first, emptied);
    }
    merge(tx, first);
}

/// Moves the block after `ix` onto the end of `ix` and returns the seam.
/// One of the two places characters cross blocks.
fn merge(tx: &mut Tx, ix: usize) -> Point {
    let next = tx.remove(ix + 1);
    let seam = Point {
        block: tx.block(ix).id(),
        offset: tx.block(ix).len(),
    };
    if tx.block(ix).kind().is_multiline() {
        tx.append(ix, next);
    } else {
        append_lines(tx, ix, next);
    }
    seam
}

/// Moves `at..` into a new block of `kind` after it and returns the start of
/// that block. The other place characters cross blocks.
fn split(tx: &mut Tx, at: Point, kind: BlockKind) -> Point {
    let ix = tx.ix(at.block);
    let tail = tx.split_off(ix, at.offset);
    let new = tx.insert_after(ix, kind);
    tx.append(new, tail);
    Point {
        block: tx.block(new).id(),
        offset: 0,
    }
}

/// Appends `cut` to the end of `ix`. Each line after the first starts a new
/// block with the kind Enter would give it, so a code block's or a card's
/// lines become blocks of their own. When the first line moved its time
/// into a blank block, the later lines take that time too, so text that
/// was one block stays one capture.
fn append_lines(tx: &mut Tx, ix: usize, cut: Cut) {
    let mut ix = ix;
    let mut moved_in = None;
    for (line_no, line) in cut.lines().into_iter().enumerate() {
        if line_no == 0 {
            moved_in = tx.append(ix, line);
            continue;
        }
        ix = tx.insert_after(ix, continued(tx.block(ix).kind()));
        tx.append(ix, line);
        if let Some(began) = moved_in {
            tx.set_began(ix, began);
        }
    }
}

/// Inserts text at `at` and returns its end. Outside a code block or a card
/// each `'\n'` starts a new block with the kind Enter would give it. Text
/// placed on a picked image starts a new paragraph after it.
fn place_text(tx: &mut Tx, at: Point, text: &str, marks: MarkSet) -> Point {
    if text.is_empty() {
        return at;
    }
    let mut ix = tx.ix(at.block);
    let mut caret = at;
    if tx.block(ix).kind().is_image() {
        ix = tx.insert_after(ix, BlockKind::Paragraph);
        caret = Point {
            block: tx.block(ix).id(),
            offset: 0,
        };
    }
    if tx.block(ix).kind().is_multiline() {
        tx.insert_text(ix, caret.offset, text, marks);
        return Point {
            block: caret.block,
            offset: caret.offset + text.len() as u32,
        };
    }
    for (line_no, line) in text.split('\n').enumerate() {
        if line_no > 0 {
            let kind = continued(tx.block(tx.ix(caret.block)).kind());
            caret = split(tx, caret, kind);
        }
        let ix = tx.ix(caret.block);
        tx.insert_text(ix, caret.offset, line, marks);
        caret.offset += line.len() as u32;
    }
    caret
}

/// Enter. Returns the new caret.
fn enter(tx: &mut Tx, range: TextRange) -> Point {
    let caret = delete(tx, range);
    let ix = tx.ix(caret.block);
    let block = tx.block(ix);
    let (kind, len) = (block.kind(), block.len());
    let on_empty_last_line = caret.offset == len && block.text().ends_with('\n');
    match kind {
        BlockKind::Image { .. } if ix == 0 => {
            tx.insert_before(ix, BlockKind::Paragraph);
            caret
        }
        BlockKind::Image { .. } => {
            let new = tx.insert_after(ix, BlockKind::Paragraph);
            Point {
                block: tx.block(new).id(),
                offset: 0,
            }
        }
        BlockKind::Code(_) | BlockKind::Card if on_empty_last_line => {
            tx.remove_text(ix, len - 1..len);
            let new = tx.insert_after(ix, BlockKind::Paragraph);
            Point {
                block: tx.block(new).id(),
                offset: 0,
            }
        }
        // An empty card falls through to become a paragraph, as an empty
        // list item does, and Enter at a card's start inserts a block
        // before it, as in every kind but code.
        BlockKind::Code(_) | BlockKind::Card if kind.is_code() || caret.offset > 0 => {
            tx.insert_text(ix, caret.offset, "\n", MarkSet::EMPTY);
            Point {
                block: caret.block,
                offset: caret.offset + 1,
            }
        }
        _ if len == 0 && kind != BlockKind::Paragraph => {
            tx.set_kind(ix, BlockKind::Paragraph);
            caret
        }
        _ if caret.offset == 0 && len > 0 => {
            tx.insert_before(ix, continued(kind));
            caret
        }
        _ => split(tx, caret, continued(kind)),
    }
}

/// Puts images at `at` on Pages and returns what is selected after. At the
/// start of a one-line block they go before it and the caret stays. Past
/// its start the block splits, they go between the parts, and the caret
/// starts the second part, so typing goes on after a pasted screenshot. A
/// code block or a card never splits for an image, so they go after it, as
/// they go after a picked image, and the last one is picked.
fn land_images(tx: &mut Tx, at: Point, images: &[NewImage]) -> Selected {
    let mut kinds = images.iter().map(|new| BlockKind::Image {
        image: new.image,
        fit: ImageFit::Own(ImageWidth::clamped(new.width).expect(FINITE)),
    });
    let first = kinds.next().expect("a validated AddImages holds an image");
    let ix = tx.ix(at.block);
    let kind = tx.block(ix).kind();
    let (mut last, caret) = if kind.is_image() || kind.is_multiline() {
        (tx.insert_after(ix, first), None)
    } else if at.offset == 0 {
        (tx.insert_before(ix, first), Some(at))
    } else {
        let rest = split(tx, at, continued(kind));
        (tx.insert_after(ix, first), Some(rest))
    };
    for kind in kinds {
        last = tx.insert_after(last, kind);
    }
    Selected::Text(Selection::caret(caret.unwrap_or(Point {
        block: tx.block(last).id(),
        offset: 0,
    })))
}

/// Removes the picked image at `ix` and returns where the caret goes: the
/// end of the block before, else the start of the block after, which is a
/// new empty paragraph when the image was the only block. Its ink goes
/// there too.
fn remove_picked(tx: &mut Tx, ix: usize) -> Point {
    tx.remove_blocks(ix..ix + 1);
    landing(tx, ix)
}

/// Where the caret goes once the blocks from `ix` on are removed: the end
/// of the block before, else the start of the block now at `ix`.
fn landing(tx: &Tx, ix: usize) -> Point {
    match ix.checked_sub(1) {
        Some(before) => Point {
            block: tx.block(before).id(),
            offset: tx.block(before).len(),
        },
        None => Point {
            block: tx.block(0).id(),
            offset: 0,
        },
    }
}

/// Changes one block's kind. Going from a code block or a card to a one-line
/// kind, its lines become blocks through `append_lines`, and `points` inside
/// it move to the block of their line.
fn set_kind(tx: &mut Tx, ix: usize, kind: BlockKind, points: &mut [Point]) {
    let block = tx.block(ix);
    let id = block.id();
    if !block.kind().is_multiline() || kind.is_multiline() || !block.text().contains('\n') {
        tx.set_kind(ix, kind);
        return;
    }
    let code = tx.split_off(ix, 0);
    let text = code.text().to_owned();
    tx.set_kind(ix, kind);
    append_lines(tx, ix, code);
    for point in points.iter_mut().filter(|point| point.block == id) {
        let before = &text[..point.offset as usize];
        let line = before.matches('\n').count();
        let line_start = before.rfind('\n').map_or(0, |i| i + 1) as u32;
        *point = Point {
            block: tx.block(ix + line).id(),
            offset: point.offset - line_start,
        };
    }
}

fn toggle_mark(tx: &mut Tx, range: TextRange, mark: Mark) {
    let on = !tx.document().marked(range, mark);
    for (ix, bytes) in tx.document().mark_spans(range) {
        tx.set_mark(ix, bytes, mark, on);
    }
}

/// The kind a Markdown prefix typed into a paragraph asks for. It fires
/// after one typed character, when the text before the caret is exactly the
/// prefix.
pub(crate) fn shortcut(doc: &Document, edit: &Edit, caret: Point) -> Option<BlockKind> {
    let Edit::Insert {
        text,
        by: InsertBy::Typing,
        ..
    } = edit
    else {
        return None;
    };
    let block = doc.block(caret.block)?;
    if clean(text).chars().count() != 1 || block.kind() != BlockKind::Paragraph {
        return None;
    }
    Some(match &block.text()[..caret.offset as usize] {
        "# " => BlockKind::Heading(HeadingLevel::One),
        "## " => BlockKind::Heading(HeadingLevel::Two),
        "### " => BlockKind::Heading(HeadingLevel::Three),
        "- " => BlockKind::Bulleted,
        "1. " => BlockKind::Numbered,
        "[] " | "[ ] " => BlockKind::Check { done: false },
        "```" => BlockKind::Code(CodeLang::Plain),
        "?? " => BlockKind::Card,
        _ => return None,
    })
}

/// Removes the prefix before `caret` and gives the block `kind`.
pub(crate) fn apply_shortcut(tx: &mut Tx, caret: Point, kind: BlockKind) -> Applied {
    let ix = tx.ix(caret.block);
    tx.remove_text(ix, 0..caret.offset);
    set_kind(tx, ix, kind, &mut []);
    Applied {
        selected: Selected::Text(Selection::caret(Point {
            block: caret.block,
            offset: 0,
        })),
        class: Class::Standalone,
    }
}
