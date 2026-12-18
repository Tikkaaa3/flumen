//! Text layout for one block, independent of where a surface places it.

use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::rc::Rc;

use flumen_model::{
    Block, BlockId, BlockKind, CardParts, HeadingLevel, Image, ImageFit, ImageHash, Mark, Rev,
    Side, Table, TextAlign, TextSize,
};
use gpui::{
    FontId, FontStyle, FontWeight, GlyphId, LineLayout, Pixels, SharedString, Size, TextRun,
    Window, WindowTextSystem, WrapBoundary, black, font, px, size, underline_y_offset,
};

use crate::platform::MONO_FONT;
use crate::rows::{self, wrapped_rows};
pub use crate::rows::{Affinity, Row};

/// How a kind looks, in pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct BlockStyle {
    pub font_size: Pixels,
    pub line_height: Pixels,
    pub weight: FontWeight,
    pub mono: bool,
    /// Room left of the text for a list marker, a checkbox, or a card's
    /// Q and A.
    pub inset: Pixels,
    /// Room right of the text inside a code block's background or a card's
    /// frame.
    pub right: Pixels,
    /// Space above the block in a column.
    pub before: Pixels,
    /// Space inside the block above and below the text, for a code block's
    /// background or a card's frame.
    pub pad: Pixels,
    /// A page break moves the block whole, as long as it fits on one sheet.
    pub whole: bool,
    /// What its box's text size multiplied every length above by, which
    /// a list's marker, a checkbox, and a card's letters follow too.
    pub scale: f32,
    /// How far a list line sits in for its depth, already part of `inset`.
    /// Its marker or checkbox moves in with it.
    pub indent: Pixels,
    /// Room under the block's text on a canvas, where a link card shows
    /// its address and a note card its kind.
    pub below: Pixels,
}

/// How much room a note card or a link card keeps under its title, at
/// Pages' text size.
pub const CARD_BELOW: f32 = 22.;

/// How far each level of a list sits in from the one before it.
pub const DEPTH_STEP: Pixels = px(24.);

/// The room inside a code block above and below its text: as tall as the
/// language label with its inset at Pages' zoom (see `code.rs`).
pub const CODE_PAD: Pixels = px(22.);

/// A callout's text starts this far in, past its icon.
pub const CALLOUT_INSET: Pixels = px(38.);

/// The room inside a table's cell, left and right of its text.
pub const TABLE_PAD_X: Pixels = px(10.);
/// The room inside a table's row, above and below its tallest cell's text.
pub const TABLE_PAD_Y: Pixels = px(6.);
/// The narrowest a table's column's text gets, unless the room is too
/// narrow for every column to have it, so an empty cell is easy to click.
const TABLE_MIN_COL: Pixels = px(40.);

/// A heading's weight: the design's 650, between semibold and bold.
const HEADING_WEIGHT: FontWeight = FontWeight(650.);

impl BlockStyle {
    pub fn of(kind: BlockKind) -> BlockStyle {
        let text = BlockStyle {
            font_size: px(16.),
            line_height: px(26.),
            weight: FontWeight::NORMAL,
            mono: false,
            inset: px(0.),
            right: px(0.),
            before: px(8.),
            pad: px(0.),
            whole: false,
            scale: 1.,
            indent: px(0.),
            below: px(0.),
        };
        let heading = |size: f32, line: f32, before: f32, weight| BlockStyle {
            font_size: px(size),
            line_height: px(line),
            weight,
            before: px(before),
            ..text
        };
        match kind {
            BlockKind::Paragraph => text,
            // One empty row, which the line across it fills.
            BlockKind::Divider => text,
            // Only the spacing. `image` sets the row's height from the
            // image, and an image is never placed by a guess.
            BlockKind::Image { .. } => BlockStyle {
                line_height: px(0.),
                ..text
            },
            // The title on its row, and room under it for what the card
            // shows: a link card's address, or a note card's kind.
            BlockKind::NoteCard { .. } | BlockKind::LinkCard => BlockStyle {
                weight: FontWeight::SEMIBOLD,
                below: px(CARD_BELOW),
                ..text
            },
            // Its text a little heavier, as a card's is in the design.
            BlockKind::Card => BlockStyle {
                weight: FontWeight::SEMIBOLD,
                line_height: px(30.),
                inset: px(30.),
                right: px(16.),
                before: px(12.),
                pad: px(10.),
                whole: true,
                ..text
            },
            // The design's two heading sizes, 22 and 17, in the titles'
            // face at 650, and a third at the body's size for the last level.
            BlockKind::Heading(HeadingLevel::One) => heading(22., 28., 22., HEADING_WEIGHT),
            BlockKind::Heading(HeadingLevel::Two) => heading(17., 24., 18., HEADING_WEIGHT),
            BlockKind::Heading(HeadingLevel::Three) => heading(16., 24., 14., FontWeight::SEMIBOLD),
            BlockKind::Bulleted | BlockKind::Numbered | BlockKind::Check { .. } => BlockStyle {
                inset: px(28.),
                before: px(4.),
                ..text
            },
            // A panel, with room on its left for the icon before its title and
            // on its right for the chevron that folds it.
            BlockKind::Callout(_) => BlockStyle {
                inset: CALLOUT_INSET,
                right: px(30.),
                before: px(10.),
                pad: px(8.),
                ..text
            },
            // Its rows hold their own padding, so the block has none.
            BlockKind::Table(_) => BlockStyle {
                before: px(12.),
                ..text
            },
            // Room for the bar down its left.
            BlockKind::Quote => BlockStyle {
                inset: px(20.),
                before: px(6.),
                ..text
            },
            // The pad above the first line holds the language label and
            // the Copy button, so they never cover a long first line.
            BlockKind::Code(_) => BlockStyle {
                font_size: px(14.),
                line_height: px(22.),
                mono: true,
                inset: px(16.),
                right: px(16.),
                pad: CODE_PAD,
                ..text
            },
        }
    }

    /// The same style with every length `scale` times as long, for a box's
    /// text size.
    pub fn scaled(self, scale: f32) -> BlockStyle {
        BlockStyle {
            font_size: self.font_size * scale,
            line_height: self.line_height * scale,
            inset: self.inset * scale,
            right: self.right * scale,
            before: self.before * scale,
            pad: self.pad * scale,
            scale: self.scale * scale,
            indent: self.indent * scale,
            below: self.below * scale,
            ..self
        }
    }

    /// The same style `depth` levels in, for a list line.
    pub fn at_depth(self, depth: u8) -> BlockStyle {
        let indent = DEPTH_STEP * self.scale * f32::from(depth);
        BlockStyle {
            inset: self.inset - self.indent + indent,
            indent,
            ..self
        }
    }
}

/// What one visual row paints, copied out of the one shaping. x runs from
/// the row's left edge and y from its line-box top.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct RowInk {
    pub glyphs: Vec<GlyphInk>,
    pub width: Pixels,
    pub baseline: Pixels,
    pub underline_y: Pixels,
    /// Inline code on this row, each painted as a chip.
    pub backgrounds: Vec<Chip>,
    pub strike: Option<Stroke>,
}

/// One row's part of an inline code span. A span that wraps paints one
/// chip per row, round only at the span's true ends.
#[derive(Clone, PartialEq, Debug)]
pub struct Chip {
    pub x: Range<Pixels>,
    /// The span goes on from the row before, so its left end is square.
    pub from_before: bool,
    /// The span goes on to the next row, so its right end is square.
    pub to_next: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct GlyphInk {
    pub font: FontId,
    pub id: GlyphId,
    /// x from the previous glyph of the row, or from the row's left edge
    /// for its first glyph. The painter adds these in order, as GPUI's
    /// `paint_line` does, so a glyph lands on the same subpixel.
    pub advance: Pixels,
    /// The glyph's own offset from the baseline.
    pub rise: Pixels,
    pub emoji: bool,
    /// The byte in the block's text the glyph comes from, which picks its
    /// colour in a code block.
    pub byte: u32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Stroke {
    pub x: Range<Pixels>,
    pub y: Pixels,
}

/// The rows of one block and what each paints. Held in an `Rc` so a frame
/// can keep painting it after the cache moves on, and so an unchanged block
/// is never shaped again.
pub struct BlockLayout {
    rows: Vec<Row>,
    ink: Vec<RowInk>,
    muted: bool,
    pub style: BlockStyle,
    /// Set only for a card in its editable form.
    pub card: Option<CardRows>,
    /// Set only for a card's face.
    pub face: Option<FaceRows>,
    image: Option<ImageRow>,
    /// A cloze card's two faces, shaped from the text each shows, with
    /// their offsets in the card's own text. `None` for any other block.
    cloze: Option<Box<[BlockLayout; 2]>>,
    /// A card with images: its text shaped without their tokens, with its
    /// offsets in the card's own text, and the line each image shows under.
    imaged: Option<Box<Imaged>>,
    /// On a card's face, each image: the first of its `FACE_IMAGE_ROWS`
    /// rows, and the image.
    pub face_images: Vec<(usize, ImageHash)>,
    /// How far each row sits right of the text's left edge, for a box's
    /// text centred or on the right. Its caret stops already include it;
    /// its ink doesn't, so a painter adds it. Empty when every row is on
    /// the left.
    shifts: Vec<Pixels>,
    /// Set only for a table: where its columns and its rows sit.
    table: Option<Box<TableRows>>,
    /// Set only for a card on a page in its editable form, which wears the
    /// design's strip, labels, fields, and Done button round its rows.
    pub dress: Option<CardDress>,
}

/// The room a page card's editable form keeps round its text, as the
/// design's: above the question for the strip, the Question label, and its
/// field's border; between the question and the answer for the two fields'
/// borders and the Answer label; and under the answer for its field's
/// border and the Done button. A card with no answer yet shows the Answer
/// field empty under its question, in the room under its last row.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CardDress {
    pub head: Pixels,
    pub mid: Pixels,
    pub foot: Pixels,
}

impl CardDress {
    /// At Pages' text size: the strip is as tall as a face's, 34 px, the
    /// label sits 10 px under it in a 19 px line, and each field is its rows
    /// and a 1 px border, 24 px apart, with Done 5 px under the last one,
    /// 27 px tall, and 15 px under that.
    pub const PAGE: CardDress = CardDress {
        head: px(54.),
        mid: px(26.),
        foot: px(38.),
    };
}

/// A table laid out: one row of the table is a band as tall as its tallest
/// cell, with each cell's wrapped lines inside it. The block's rows are
/// its cells' lines in text order, the first cell's lines, then the next
/// cell's, so a row's bytes stay one run of the text, and each row's band,
/// column, and top say where it shows. A page break falls between bands.
#[derive(Clone, PartialEq, Debug)]
pub struct TableRows {
    /// Each column's left edge and width from the text's left edge, its
    /// cell's padding included.
    pub cols: Vec<(Pixels, Pixels)>,
    /// Each row of the table, top to bottom.
    pub bands: Vec<Band>,
    /// The first band is a header.
    pub header: bool,
    /// Each of the block's rows: its line box's top from the block's top.
    tops: Vec<Pixels>,
    /// Each of the block's rows: its band and its column.
    cells: Vec<(usize, usize)>,
    pad: Pixels,
}

/// One row of a table: the block's rows its cells hold, and its top from
/// the block's top and its height, padding included.
#[derive(Clone, PartialEq, Debug)]
pub struct Band {
    pub rows: Range<usize>,
    pub top: Pixels,
    pub height: Pixels,
}

impl TableRows {
    /// The table's width, every column's padding included.
    pub fn width(&self) -> Pixels {
        self.cols.last().map_or(px(0.), |(x, w)| *x + *w)
    }

    /// The band and column of the block's `row`.
    pub fn cell(&self, row: usize) -> (usize, usize) {
        self.cells.get(row).copied().unwrap_or((0, 0))
    }

    /// The block's rows that cell `band`, `col` holds.
    fn cell_rows(&self, band: usize, col: usize) -> Range<usize> {
        let rows = self.bands[band].rows.clone();
        let start = rows
            .clone()
            .find(|row| self.cells[*row].1 == col)
            .unwrap_or(rows.start);
        let end = (start..rows.end)
            .find(|row| self.cells[*row].1 != col)
            .unwrap_or(rows.end);
        start..end.max(start + 1)
    }

    /// The column under `x`, from the text's left edge, or the nearer end
    /// one beyond them.
    fn col_at(&self, x: Pixels) -> usize {
        self.cols
            .iter()
            .position(|(left, width)| x < *left + *width)
            .unwrap_or(self.cols.len().saturating_sub(1))
    }
}

/// A card's text shaped without its image tokens, and each image by the
/// line it shows under.
type Imaged = (BlockLayout, Vec<(usize, ImageHash)>);

/// The rows an image on a card's face takes.
pub const FACE_IMAGE_ROWS: usize = 5;

/// One side of a card's face before it is centred: its rows, with each
/// image's rows after the line it is in, and the offsets the empty rows
/// above and below take.
struct SideRows {
    rows: Vec<Row>,
    ink: Vec<RowInk>,
    images: Vec<(usize, ImageHash)>,
    start: u32,
    end: u32,
}

/// What a card's face shows: a header row for its strip, the side showing,
/// then the band that turns it. In a box on a note space both sides take
/// as many rows as the longer one needs, so a flip moves nothing.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct FaceRows {
    pub side: Side,
    /// The row the side's text starts on; on a page, the question's.
    pub first: usize,
    /// The side has no text yet; on a page, the question.
    pub blank: bool,
    /// On a page, the band's row, which shows or hides the answer.
    pub band: Option<usize>,
    /// On a page with the answer shown, its first row, and whether it has
    /// no text yet.
    pub answer: Option<(usize, bool)>,
}

/// A card face's text inset on a page, which has no Q or A letter.
pub const PAGE_FACE_INSET: Pixels = px(16.);

/// A page card's text inset in its editable form, on both sides: its
/// field's, 16 px in from the frame, then the field's border and padding.
pub const PAGE_CARD_INSET: Pixels = px(24.);

/// What a block is laid out in: its column's width, and on Pages the
/// height of a sheet's text, so an image fits one sheet and moves to the
/// next whole. Only `surface.rs` knows these numbers. On a canvas it also
/// holds its box's text size and alignment, which an image ignores.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Room {
    pub width: Pixels,
    pub height: Option<Pixels>,
    pub size: TextSize,
    pub align: TextAlign,
    /// Where a paragraph sits in a card box on a note space, as the
    /// design's boxes have a title and a body.
    pub lead: Lead,
}

/// A paragraph's part in a card box on a note space: its first line is
/// the box's bold title, and the lines under it its quieter body.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Lead {
    #[default]
    None,
    Title,
    Body,
}

impl Room {
    /// How a block of `kind` looks at this room's text size.
    pub fn style(self, kind: BlockKind) -> BlockStyle {
        let mut style = BlockStyle::of(kind);
        if kind == BlockKind::Paragraph {
            match self.lead {
                Lead::None => {}
                Lead::Title => {
                    style.weight = FontWeight::SEMIBOLD;
                    style.line_height = px(24.);
                }
                Lead::Body => {
                    style.font_size = px(14.);
                    style.line_height = px(21.);
                    style.before = px(4.);
                }
            }
        }
        // On a page a card's text sits in the design's fields, 24 px in from
        // its frame on both sides, with no Q or A letter on its left.
        if kind == BlockKind::Card && self.height.is_some() {
            style.inset = PAGE_CARD_INSET;
            style.right = PAGE_CARD_INSET;
        }
        match self.size {
            TextSize::Medium => style,
            size => style.scaled(size.scale()),
        }
    }

    /// The same room with `lead`.
    pub fn with_lead(self, lead: Lead) -> Room {
        Room { lead, ..self }
    }

    /// How `block` looks at this room's text size, at its depth.
    pub fn block_style(self, block: &Block) -> BlockStyle {
        self.style(block.kind()).at_depth(block.depth())
    }

    /// The same room as wide as `width`, its rows on the left, as a box
    /// that fits its text measures them.
    pub fn measuring(self, width: Pixels) -> Room {
        Room {
            width,
            align: TextAlign::Left,
            ..self
        }
    }

    /// The size an image shows at: its own width kept inside the room on
    /// Pages, or its box's width on a canvas, with its aspect kept.
    pub fn image(self, image: Image, fit: ImageFit) -> Size<Pixels> {
        let aspect = image.size.aspect();
        let mut width = match fit {
            ImageFit::Own(own) => px(own.get()).min(self.width),
            ImageFit::Box => self.width,
        };
        if let Some(height) = self.height {
            width = width.min(height / aspect);
        }
        size(width, width * aspect)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ImageRow {
    pub hash: ImageHash,
    pub size: Size<Pixels>,
}

/// Where a card's answer starts among its rows, and which of its parts is
/// empty and shows a placeholder.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CardRows {
    pub blank_question: bool,
    /// `None` until the text holds a `'\n'`, so there is no divider yet.
    pub answer: Option<AnswerRows>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct AnswerRows {
    /// The answer's first row. The divider runs along its top.
    pub first: usize,
    pub blank: bool,
}

impl CardRows {
    fn of(text: &str, rows: &[Row]) -> CardRows {
        let parts = CardParts::of(text);
        CardRows {
            blank_question: parts.question.is_empty(),
            answer: parts.answer.and_then(|answer| {
                Some(AnswerRows {
                    first: rows.iter().position(|row| row.line > 0)?,
                    blank: answer.is_empty(),
                })
            }),
        }
    }
}

impl BlockLayout {
    /// A layout from rows alone, which paints nothing. Motion and surface
    /// tests build these without a window.
    #[cfg(test)]
    pub fn from_rows(rows: Vec<Row>, style: BlockStyle) -> BlockLayout {
        BlockLayout {
            cloze: None,
            ink: vec![RowInk::default(); rows.len()],
            rows,
            muted: false,
            style,
            card: None,
            face: None,
            image: None,
            imaged: None,
            face_images: vec![],
            shifts: vec![],
            table: None,
            dress: None,
        }
    }

    /// The layout of this card's face on a page: its question, then a band
    /// row, then on the `Answer` side its answer. `None` when this is not a
    /// card in its editable form.
    pub fn page_face(&self, side: Side) -> Option<BlockLayout> {
        self.paper_face(side, false)
    }

    /// The layout of this card's face in a box on a note space: as on a
    /// page, with the shorter side's rows padded to the longer's before
    /// the band, so a flip turns it over in place and its box stays put.
    pub fn box_face(&self, side: Side) -> Option<BlockLayout> {
        self.paper_face(side, true)
    }

    fn paper_face(&self, side: Side, even: bool) -> Option<BlockLayout> {
        let card = self.card?;
        let (question, answer, blank_question, blank_answer) = match &self.cloze {
            // A cloze card shows its sentence blanked, and the sentence
            // filled in below once it opens.
            Some(faces) => {
                let [question, answer] = &**faces;
                (
                    question.side_rows(0..question.rows.len(), &[]),
                    answer.side_rows(0..answer.rows.len(), &[]),
                    false,
                    false,
                )
            }
            None => {
                let (from, card, images) = match &self.imaged {
                    Some(imaged) => (&imaged.0, imaged.0.card?, imaged.1.as_slice()),
                    None => (self, card, &[][..]),
                };
                let split = card.answer.map_or(from.rows.len(), |answer| answer.first);
                let question = from.side_rows(0..split, images);
                let answer = from.side_rows(split..from.rows.len(), images);
                let blank_question = card.blank_question && question.images.is_empty();
                let blank_answer =
                    card.answer.is_none_or(|answer| answer.blank) && answer.images.is_empty();
                (question, answer, blank_question, blank_answer)
            }
        };
        let empty = |at: u32| Row {
            line: 0,
            bytes: at..at,
            stops: vec![(at, px(0.))],
            cells: vec![],
        };
        // A header row first, where the card's strip shows its name and
        // its `×`, then the side showing, as the design turns a card over:
        // the question, or after a flip the answer in its place, then the
        // band that turns it.
        let tallest = question.rows.len().max(answer.rows.len()).max(1);
        let (shown, blank) = match side {
            Side::Question => (question, blank_question),
            Side::Answer => (answer, blank_answer),
        };
        let mut rows = vec![empty(shown.start)];
        let mut ink = vec![RowInk::default()];
        let images: Vec<(usize, ImageHash)> = shown
            .images
            .iter()
            .map(|(row, hash)| (row + 1, *hash))
            .collect();
        if shown.rows.is_empty() {
            rows.push(empty(shown.start));
            ink.push(RowInk::default());
        }
        rows.extend(shown.rows);
        ink.extend(shown.ink);
        while even && rows.len() < tallest + 1 {
            rows.push(empty(shown.end));
            ink.push(RowInk::default());
        }
        let band = rows.len();
        rows.push(empty(shown.end));
        ink.push(RowInk::default());
        Some(BlockLayout {
            rows,
            ink,
            muted: false,
            style: BlockStyle {
                inset: PAGE_FACE_INSET,
                ..self.style
            },
            card: None,
            face: Some(FaceRows {
                side,
                first: 1,
                blank,
                band: Some(band),
                answer: None,
            }),
            image: None,
            cloze: None,
            imaged: None,
            face_images: images,
            shifts: vec![],
            table: None,
            dress: None,
        })
    }

    /// The `shown` rows as one side of a face, with `FACE_IMAGE_ROWS` empty
    /// rows after each line that holds an image, one run per image.
    fn side_rows(&self, shown: Range<usize>, images: &[(usize, ImageHash)]) -> SideRows {
        let end_of_text = self.rows.last().map_or(0, |row| row.bytes.end);
        let start = self
            .rows
            .get(shown.start)
            .map_or(end_of_text, |row| row.bytes.start);
        let end = shown
            .end
            .checked_sub(1)
            .filter(|_| !shown.is_empty())
            .map_or(end_of_text, |last| self.rows[last].bytes.end);
        let mut side = SideRows {
            rows: vec![],
            ink: vec![],
            images: vec![],
            start,
            end,
        };
        for ix in shown {
            let row = &self.rows[ix];
            side.rows.push(row.clone());
            side.ink.push(self.ink[ix].clone());
            let ends_line = self
                .rows
                .get(ix + 1)
                .is_none_or(|next| next.line != row.line);
            if !ends_line {
                continue;
            }
            for (_, hash) in images.iter().filter(|(line, _)| *line == row.line) {
                side.images.push((side.rows.len(), *hash));
                for _ in 0..FACE_IMAGE_ROWS {
                    side.rows.push(Row {
                        line: row.line,
                        bytes: row.bytes.end..row.bytes.end,
                        stops: vec![(row.bytes.end, px(0.))],
                        cells: vec![],
                    });
                    side.ink.push(RowInk::default());
                }
            }
        }
        side
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn image(&self) -> Option<ImageRow> {
        self.image
    }

    /// How far `row`'s line box reaches from the text's left edge: the
    /// image's width, or the row's last caret stop.
    pub fn line_width(&self, row: usize) -> Pixels {
        match self.image {
            Some(image) => image.size.width,
            None => self.rows[row].stops.last().map_or(px(0.), |(_, x)| *x),
        }
    }

    /// How far `row`'s text reaches from where it starts, which is its line
    /// box less the room an alignment leaves on its left.
    pub fn text_width(&self, row: usize) -> Pixels {
        self.line_width(row) - self.shift(row)
    }

    /// How far right of the text's left edge `row` starts: zero unless its
    /// box's text is centred or on the right.
    pub fn shift(&self, row: usize) -> Pixels {
        self.shifts.get(row).copied().unwrap_or_default()
    }

    pub fn ink(&self, row: usize) -> &RowInk {
        &self.ink[row]
    }

    pub fn muted(&self) -> bool {
        self.muted
    }

    pub fn line_height(&self) -> Pixels {
        self.style.line_height
    }

    /// A table's columns and rows, for a table.
    pub fn table(&self) -> Option<&TableRows> {
        self.table.as_deref()
    }

    /// The top of `row`'s line box from the block's top.
    pub fn row_top(&self, row: usize) -> Pixels {
        match &self.table {
            Some(table) => table.tops.get(row).copied().unwrap_or_default(),
            None => self.style.line_height * row as f32 + self.dressed_above(row),
        }
    }

    /// The first row of a card's answer, when it has one.
    pub fn answer_first(&self) -> Option<usize> {
        Some(self.card?.answer?.first)
    }

    /// The room a dressed card keeps right above `row`: the head above its
    /// first row, the room between its fields above its answer's.
    fn dress_above(&self, row: usize) -> Pixels {
        let Some(dress) = self.dress else {
            return px(0.);
        };
        match row {
            0 => dress.head,
            row if self.answer_first() == Some(row) => dress.mid,
            _ => px(0.),
        }
    }

    /// The room a dressed card keeps right under `row`: under its last row
    /// the foot, and before it the empty Answer field while there is no
    /// answer yet.
    fn dress_below(&self, row: usize) -> Pixels {
        match self.dress {
            Some(dress) if row + 1 == self.rows.len() => match self.answer_first() {
                Some(_) => dress.foot,
                None => dress.mid + self.style.line_height + dress.foot,
            },
            _ => px(0.),
        }
    }

    /// All the room a dressed card keeps above `row`.
    fn dressed_above(&self, row: usize) -> Pixels {
        let Some(dress) = self.dress else {
            return px(0.);
        };
        let mid = match self.answer_first() {
            Some(first) if first <= row => dress.mid,
            _ => px(0.),
        };
        dress.head + mid
    }

    /// How tall the unit of `row` stands, outside a table: its line and
    /// the room a dressed card keeps round it.
    fn unit_height(&self, row: usize) -> Pixels {
        self.dress_above(row) + self.style.line_height + self.dress_below(row)
    }

    /// The top of what a page break keeps `row` with: its table row's band,
    /// or the row itself with the room a dressed card keeps above it.
    fn unit_top(&self, row: usize) -> Pixels {
        match &self.table {
            Some(table) => table.bands[table.cell(row).0].top,
            None => self.row_top(row) - self.dress_above(row),
        }
    }

    /// How far below the top of a piece that starts at row `start` the line
    /// box of `row` sits.
    pub fn row_offset(&self, start: usize, row: usize) -> Pixels {
        self.row_top(row) - self.unit_top(start)
    }

    /// How tall the rows of `rows` stand together, as one piece.
    pub fn span(&self, rows: Range<usize>) -> Pixels {
        if rows.is_empty() {
            return px(0.);
        }
        match &self.table {
            Some(table) => {
                let last = &table.bands[table.cell(rows.end - 1).0];
                last.top + last.height - self.unit_top(rows.start)
            }
            None if self.dress.is_some() => {
                let last = rows.end - 1;
                self.unit_top(last) + self.unit_height(last) - self.unit_top(rows.start)
            }
            None => self.style.line_height * rows.len() as f32,
        }
    }

    /// What a page break never cuts, in order, each with its height: a
    /// table's rows, or every row on its own.
    pub fn units(&self) -> Vec<(Range<usize>, Pixels)> {
        match &self.table {
            Some(table) => table
                .bands
                .iter()
                .map(|band| (band.rows.clone(), band.height))
                .collect(),
            None => (0..self.rows.len())
                .map(|row| (row..row + 1, self.unit_height(row)))
                .collect(),
        }
    }

    /// The row among `rows` nearest a point `dy` below the top of the piece
    /// that starts at `rows.start` and `x` right of the text's left edge.
    /// In a table the point's band and column pick the cell, and its y the
    /// line in it.
    pub fn row_near(&self, rows: Range<usize>, dy: Pixels, x: Pixels) -> usize {
        let last = rows.end.max(rows.start + 1) - 1;
        let Some(table) = &self.table else {
            if self.dress.is_some() {
                let y = dy + self.unit_top(rows.start);
                return (rows.start..last)
                    .find(|row| y < self.unit_top(*row) + self.unit_height(*row))
                    .unwrap_or(last);
            }
            let ix = (dy / self.style.line_height).floor().max(0.) as usize;
            return (rows.start + ix).min(last);
        };
        let y = dy + self.unit_top(rows.start);
        let (first_band, last_band) = (table.cell(rows.start).0, table.cell(last).0);
        let band = (first_band..=last_band)
            .find(|band| y < table.bands[*band].top + table.bands[*band].height)
            .unwrap_or(last_band);
        let cell = table.cell_rows(band, table.col_at(x));
        let line = ((y - table.bands[band].top - table.pad) / self.style.line_height).floor();
        (cell.start + line.max(0.) as usize).min(cell.end - 1)
    }

    /// The row Up or Down goes to from `row`, aiming for `x` from the
    /// text's left edge: in a table the line above or below in its cell,
    /// else the cell above or below in that column. `None` past the
    /// block's first or last row.
    pub fn row_step(&self, row: usize, forward: bool, x: Pixels) -> Option<usize> {
        let Some(table) = &self.table else {
            return match forward {
                true => (row + 1 < self.rows.len()).then_some(row + 1),
                false => row.checked_sub(1),
            };
        };
        let (band, col) = table.cell(row);
        let cell = table.cell_rows(band, col);
        match forward {
            true if row + 1 < cell.end => Some(row + 1),
            false if row > cell.start => Some(row - 1),
            true => (band + 1 < table.bands.len())
                .then(|| table.cell_rows(band + 1, table.col_at(x)).start),
            false => band
                .checked_sub(1)
                .map(|above| table.cell_rows(above, table.col_at(x)).end - 1),
        }
    }

    /// The row Up or Down lands on coming into the block: its last row
    /// from below, its first from above, in a table in the column of `x`.
    pub fn edge_row(&self, from_below: bool, x: Pixels) -> usize {
        let Some(table) = &self.table else {
            return if from_below { self.rows.len() - 1 } else { 0 };
        };
        match from_below {
            true => table.cell_rows(table.bands.len() - 1, table.col_at(x)).end - 1,
            false => table.cell_rows(0, table.col_at(x)).start,
        }
    }

    /// The row a caret at `offset` is drawn on.
    pub fn row_of(&self, offset: u32, affinity: Affinity) -> usize {
        rows::row_of(&self.rows, offset, affinity)
    }

    /// The x of `offset` on `row`, from the text's left edge.
    pub fn x_for(&self, row: usize, offset: u32) -> Pixels {
        rows::x_for(&self.rows, row, offset)
    }

    /// The caret offset nearest `x` on `row`, with the affinity that keeps
    /// the caret on that row.
    pub fn offset_at(&self, row: usize, x: Pixels) -> (u32, Affinity) {
        rows::offset_at(&self.rows, row, x)
    }
}

/// Shapes a block's text in `room`. A shaping error leaves one empty row,
/// so the block still takes a line and accepts the caret.
pub fn shape(block: &Block, room: Room, window: &Window) -> BlockLayout {
    shape_with(block, room, window.text_system())
}

pub fn shape_with(block: &Block, room: Room, text_system: &WindowTextSystem) -> BlockLayout {
    let mut layout = shape_text(block, room, text_system);
    if block.kind() == BlockKind::Card && flumen_model::has_clozes(block.text()) {
        let face = |revealed| cloze_face(block, revealed, room, text_system);
        layout.cloze = face(false).zip(face(true)).map(|(q, a)| Box::new([q, a]));
    } else if block.kind() == BlockKind::Card
        && let Some(shown) = flumen_model::card_display(block.text(), block.marks())
    {
        layout.imaged = shaped_as(
            block,
            shown.text,
            shown.marks,
            &shown.source,
            room,
            text_system,
        )
        .map(|face| Box::new((face, shown.images)));
    }
    layout
}

/// `block` shaped from `text` it shows instead of its own, with its rows'
/// offsets turned back into its own text by `source`, so a click lands
/// where it points. `None` when that text can't make a block.
fn shaped_as(
    block: &Block,
    text: String,
    marks: flumen_model::Marks,
    source: &[u32],
    room: Room,
    text_system: &WindowTextSystem,
) -> Option<BlockLayout> {
    let shown = Block::from_stored(
        block.id(),
        block.space(),
        None,
        block.order().clone(),
        BlockKind::Card,
        text,
        marks,
        None,
    )
    .ok()?;
    let mut layout = shape_text(&shown, room, text_system);
    let source = |at: u32| source.get(at as usize).copied().unwrap_or(at);
    for row in &mut layout.rows {
        row.bytes = source(row.bytes.start)..source(row.bytes.end);
        for (at, _) in &mut row.stops {
            *at = source(*at);
        }
    }
    Some(layout)
}

/// One side of a cloze card's face, shaped from the text it shows, with its
/// rows' offsets turned back into the card's own text so a click on it
/// lands where it points. `None` when that text can't make a block.
fn cloze_face(
    block: &Block,
    revealed: bool,
    room: Room,
    text_system: &WindowTextSystem,
) -> Option<BlockLayout> {
    let face = flumen_model::note_face(block.text(), block.marks(), revealed);
    shaped_as(
        block,
        face.text,
        face.marks,
        &face.source,
        room,
        text_system,
    )
}

/// A block's text shaped in `room`, without a cloze card's faces.
fn shape_text(block: &Block, room: Room, text_system: &WindowTextSystem) -> BlockLayout {
    if let Some(table) = block.kind().table() {
        return shape_table(block, table, room, text_system);
    }
    let style = room.block_style(block);
    let text = SharedString::from(block.text().to_owned());
    let runs = text_runs(block, &style);
    let wrap = wrap_width(&style, room.width);
    let done = matches!(block.kind(), BlockKind::Check { done: true });
    // A card box's body is quieter than its title, as in the design.
    let muted = done || (room.lead == Lead::Body && block.kind() == BlockKind::Paragraph);
    let code = code_spans(block);
    let glyph_width = |font| text_system.bounding_box(font, style.font_size).size.width;
    let mut rows = vec![];
    let mut ink = vec![];
    match text_system.shape_text(text, style.font_size, &runs, Some(wrap), None) {
        Ok(lines) => {
            rows = wrapped_rows(&lines);
            let mut start = 0u32;
            for line in &lines {
                let layout = &line.unwrapped_layout;
                let wraps = line.wrap_boundaries();
                ink.extend(line_ink(
                    layout,
                    wraps,
                    start,
                    style.line_height,
                    &code,
                    done,
                    &glyph_width,
                ));
                start += layout.len as u32 + 1;
            }
        }
        Err(error) => log_shape_error_once(&format!("{error:#}")),
    }
    if rows.is_empty() {
        rows.push(Row {
            line: 0,
            bytes: 0..0,
            stops: vec![(0, px(0.))],
            cells: vec![],
        });
        ink.push(RowInk::default());
    }
    // A folded callout shows its title alone, so its body takes no room
    // and no caret lands there.
    if block.kind().callout().is_some_and(|callout| callout.folded) {
        let title = rows.iter().take_while(|row| row.line == 0).count().max(1);
        rows.truncate(title);
        ink.truncate(title);
    }
    let card = (block.kind() == BlockKind::Card).then(|| CardRows::of(block.text(), &rows));
    let dress = (block.kind() == BlockKind::Card && room.height.is_some()).then_some(CardDress {
        head: CardDress::PAGE.head * style.scale,
        mid: CardDress::PAGE.mid * style.scale,
        foot: CardDress::PAGE.foot * style.scale,
    });
    // A card, a code block, and a callout are panels, and their rows stay
    // on the left.
    let aligns = !matches!(
        block.kind(),
        BlockKind::Card | BlockKind::Code(_) | BlockKind::Callout(_)
    );
    let shifts = match room.align {
        TextAlign::Left => vec![],
        align if aligns => align_rows(&mut rows, wrap, align),
        _ => vec![],
    };
    BlockLayout {
        rows,
        ink,
        muted,
        style,
        card,
        face: None,
        image: None,
        cloze: None,
        imaged: None,
        face_images: vec![],
        shifts,
        table: None,
        dress,
    }
}

/// A table's cells shaped each at its column's width: columns share the
/// room by how wide their text is, a column that fits keeping its own
/// width and the rest sharing what is left. Each cell's lines take its
/// column's alignment, and each table row is as tall as its tallest cell.
fn shape_table(
    block: &Block,
    table: Table,
    room: Room,
    text_system: &WindowTextSystem,
) -> BlockLayout {
    let style = room.block_style(block);
    let text = block.text();
    let runs = text_runs(block, &style);
    let code = code_spans(block);
    let glyph_width = |font| text_system.bounding_box(font, style.font_size).size.width;
    let cells = flumen_model::table_cells(text);
    let cols = cells.iter().map(Vec::len).max().unwrap_or(1);
    let (pad_x, pad_y) = (TABLE_PAD_X * style.scale, TABLE_PAD_Y * style.scale);
    let shape = |range: &Range<u32>, wrap: Option<Pixels>| {
        if range.is_empty() {
            return None;
        }
        let cell = SharedString::from(text[range.start as usize..range.end as usize].to_owned());
        let runs = slice_runs(&runs, range.clone());
        match text_system.shape_text(cell, style.font_size, &runs, wrap, None) {
            Ok(lines) => lines.into_iter().next(),
            Err(error) => {
                log_shape_error_once(&format!("{error:#}"));
                None
            }
        }
    };
    let natural: Vec<Vec<_>> = cells
        .iter()
        .map(|row| row.iter().map(|range| shape(range, None)).collect())
        .collect();
    let mut wants = vec![TABLE_MIN_COL * style.scale; cols];
    for row in &natural {
        for (col, line) in row.iter().enumerate() {
            if let Some(line) = line {
                wants[col] = wants[col].max(line.unwrapped_layout.width.ceil());
            }
        }
    }
    let room_for_text = (room.width - pad_x * 2. * cols as f32).max(px(8.) * cols as f32);
    let widths = shared_widths(&wants, room_for_text);
    let mut col_geom = Vec::with_capacity(cols);
    let mut x = px(0.);
    for width in &widths {
        col_geom.push((x, *width + pad_x * 2.));
        x += *width + pad_x * 2.;
    }
    let line_height = style.line_height;
    let (mut rows, mut ink, mut shifts) = (vec![], vec![], vec![]);
    let (mut tops, mut cell_of, mut bands) = (vec![], vec![], vec![]);
    let mut top = px(0.);
    let mut line_id = 0;
    for (r, row) in cells.iter().enumerate() {
        let first = rows.len();
        let mut tallest = 1;
        for (c, range) in row.iter().enumerate() {
            let width = widths[c.min(cols - 1)];
            let wrapped;
            let shaped = match &natural[r][c] {
                Some(line) if line.unwrapped_layout.width > width => {
                    wrapped = shape(range, Some(width));
                    wrapped.as_ref()
                }
                other => other.as_ref(),
            };
            let (cell_rows, cell_ink) = match shaped {
                Some(line) => {
                    let layout = &line.unwrapped_layout;
                    let wraps = line.wrap_boundaries();
                    let cell_rows = crate::rows::line_rows(layout, wraps, line_id, range.start);
                    let cell_ink = line_ink(
                        layout,
                        wraps,
                        range.start,
                        line_height,
                        &code,
                        false,
                        &glyph_width,
                    );
                    (cell_rows, cell_ink)
                }
                None => (
                    vec![Row {
                        line: line_id,
                        bytes: range.start..range.start,
                        stops: vec![(range.start, px(0.))],
                        cells: vec![],
                    }],
                    vec![RowInk::default()],
                ),
            };
            tallest = tallest.max(cell_rows.len());
            let share = table.align(c).share();
            for (k, (mut cell_row, row_ink)) in cell_rows.into_iter().zip(cell_ink).enumerate() {
                let reach = cell_row.stops.last().map_or(px(0.), |(_, x)| *x);
                let shift =
                    col_geom[c.min(cols - 1)].0 + pad_x + ((width - reach) * share).max(px(0.));
                for (_, x) in &mut cell_row.stops {
                    *x += shift;
                }
                rows.push(cell_row);
                ink.push(row_ink);
                shifts.push(shift);
                tops.push(top + pad_y + line_height * k as f32);
                cell_of.push((r, c));
            }
            line_id += 1;
        }
        let height = line_height * tallest as f32 + pad_y * 2.;
        bands.push(Band {
            rows: first..rows.len(),
            top,
            height,
        });
        top += height;
    }
    BlockLayout {
        rows,
        ink,
        muted: false,
        style,
        card: None,
        face: None,
        image: None,
        cloze: None,
        imaged: None,
        face_images: vec![],
        shifts,
        table: Some(Box::new(TableRows {
            cols: col_geom,
            bands,
            header: table.header,
            tops,
            cells: cell_of,
            pad: pad_y,
        })),
        dress: None,
    }
}

/// Each column's text width: what it wants while every column fits in
/// `room`, else the columns that want less than an even share keep it and
/// the others share what is left evenly.
fn shared_widths(wants: &[Pixels], room: Pixels) -> Vec<Pixels> {
    let total: f32 = wants.iter().map(|w| f32::from(*w)).sum();
    if total <= f32::from(room) || wants.is_empty() {
        return wants.to_vec();
    }
    let mut fixed = vec![false; wants.len()];
    let (mut left, mut count) = (room, wants.len());
    loop {
        let share = left / count as f32;
        let mut changed = false;
        for (col, want) in wants.iter().enumerate() {
            if !fixed[col] && *want <= share {
                fixed[col] = true;
                left -= *want;
                count -= 1;
                changed = true;
            }
        }
        if !changed || count == 0 {
            break;
        }
    }
    let share = (left / count.max(1) as f32).max(px(8.));
    wants
        .iter()
        .zip(fixed)
        .map(|(want, fixed)| if fixed { *want } else { share })
        .collect()
}

/// The runs of `runs`, which tile a block's text, that cover `range`, cut
/// to it.
fn slice_runs(runs: &[TextRun], range: Range<u32>) -> Vec<TextRun> {
    let mut out = vec![];
    let mut at = 0u32;
    for run in runs {
        let (lo, hi) = (at, at + run.len as u32);
        at = hi;
        let (from, to) = (lo.max(range.start), hi.min(range.end));
        if from < to {
            let mut cut = run.clone();
            cut.len = (to - from) as usize;
            out.push(cut);
        }
    }
    out
}

/// Moves each row right by its share of the room it leaves in `wrap`, its
/// caret stops with it, and gives how far each one moved.
fn align_rows(rows: &mut [Row], wrap: Pixels, align: TextAlign) -> Vec<Pixels> {
    rows.iter_mut()
        .map(|row| {
            let width = row.stops.last().map_or(px(0.), |(_, x)| *x);
            let shift = ((wrap - width) * align.share()).max(px(0.));
            for (_, x) in &mut row.stops {
                *x += shift;
            }
            shift
        })
        .collect()
}

/// An image block's layout: one row as tall as the image shows, with one
/// caret stop at x = 0 and a line box as wide as the image. It needs no
/// text system, so an image is measured on sight. `None` for text.
pub fn image(block: &Block, room: Room) -> Option<BlockLayout> {
    let BlockKind::Image { image, fit } = block.kind() else {
        return None;
    };
    Some(image_sized(block, image, room.image(image, fit)))
}

/// An image block's layout at `width`, as a drag of its corner shows it
/// before the width is stored. `None` for text.
pub fn image_at(block: &Block, room: Room, width: Pixels) -> Option<BlockLayout> {
    let BlockKind::Image { image, .. } = block.kind() else {
        return None;
    };
    let shown = Room {
        width: width.min(room.width),
        ..room
    };
    Some(image_sized(block, image, shown.image(image, ImageFit::Box)))
}

fn image_sized(block: &Block, image: Image, size: Size<Pixels>) -> BlockLayout {
    BlockLayout {
        rows: vec![Row {
            line: 0,
            bytes: 0..0,
            stops: vec![(0, px(0.))],
            cells: vec![],
        }],
        ink: vec![RowInk {
            width: size.width,
            ..RowInk::default()
        }],
        muted: false,
        style: BlockStyle {
            line_height: size.height,
            ..BlockStyle::of(block.kind())
        },
        card: None,
        face: None,
        image: Some(ImageRow {
            hash: image.hash,
            size,
        }),
        cloze: None,
        imaged: None,
        face_images: vec![],
        shifts: vec![],
        table: None,
        dress: None,
    }
}

fn log_shape_error_once(error: &dyn std::fmt::Display) {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| eprintln!("flumen: shaping a block failed: {error:#}"));
}

/// What each visual row of one line paints. This follows GPUI's
/// `paint_line` and `paint_line_background` (`text_system/line.rs`) step for
/// step, so a row paints the glyphs, backgrounds, and strike GPUI would.
/// `glyph_width` is a font's bounding-box width at the block's size, which
/// GPUI uses to widen a decoration that would otherwise be empty.
fn line_ink(
    layout: &LineLayout,
    wraps: &[WrapBoundary],
    start: u32,
    line_height: Pixels,
    code: &[Range<u32>],
    strike: bool,
    glyph_width: &dyn Fn(FontId) -> Pixels,
) -> Vec<RowInk> {
    let padding_top = (line_height - layout.ascent - layout.descent) / 2.;
    let baseline = padding_top + layout.ascent;
    let blank = RowInk {
        baseline,
        underline_y: underline_y_offset(line_height, layout.ascent, layout.descent),
        ..RowInk::default()
    };
    let strike_y = (layout.ascent * 0.5 + baseline) * 0.5;
    let styles = decoration_runs(layout.len, start, code);
    let mut styles = styles.iter();
    let mut boundaries = wraps.iter().peekable();
    let mut rows = vec![];
    let mut row = blank.clone();
    let (mut x, mut prev, mut first_x, mut half) = (px(0.), px(0.), px(0.), px(0.));
    let mut run_end = 0;
    let mut background: Option<Pixels> = None;
    // The span in `background` began on a row before this one.
    let mut carried = false;
    let mut struck: Option<Pixels> = None;
    for (run_ix, run) in layout.runs.iter().enumerate() {
        half = glyph_width(run.font_id) / 2.;
        for (glyph_ix, glyph) in run.glyphs.iter().enumerate() {
            let mut advance = glyph.position.x - prev;
            x += advance;
            if run_ix == 0 && glyph_ix == 0 {
                first_x = x;
            }
            if boundaries.peek() == Some(&&WrapBoundary { run_ix, glyph_ix }) {
                boundaries.next();
                if let Some(from) = background {
                    let from = if from == x { from - half } else { from };
                    let goes_on = glyph.index < run_end;
                    row.backgrounds.push(Chip {
                        x: from..x,
                        from_before: carried,
                        to_next: goes_on,
                    });
                    background = goes_on.then_some(px(0.));
                    carried = goes_on;
                }
                if let Some(from) = struck {
                    let from = if from == x { from - half } else { from };
                    row.strike = Some(Stroke {
                        x: from..x,
                        y: strike_y,
                    });
                    struck = (glyph.index < run_end).then_some(px(0.));
                }
                row.width = x;
                rows.push(std::mem::replace(&mut row, blank.clone()));
                x = px(0.);
                advance = px(0.);
            }
            prev = glyph.position.x;

            let mut finished_background = None;
            let mut finished_strike = None;
            if glyph.index >= run_end {
                let mut style = styles.next();
                while let Some(&(len, _)) = style {
                    if glyph.index < run_end + len {
                        break;
                    }
                    run_end += len;
                    style = styles.next();
                }
                match style {
                    Some(&(len, is_code)) => {
                        if background.is_some() && !is_code {
                            finished_background = background.take();
                        }
                        if is_code && background.is_none() {
                            background = Some(x);
                            carried = false;
                        }
                        if strike {
                            struck.get_or_insert(x);
                        }
                        run_end += len;
                    }
                    None => {
                        run_end = layout.len;
                        finished_background = background.take();
                        finished_strike = struck.take();
                    }
                }
            }
            if let Some(from) = finished_background
                && from != x
            {
                row.backgrounds.push(Chip {
                    x: from..x,
                    from_before: carried,
                    to_next: false,
                });
            }
            if let Some(from) = finished_strike {
                let from = if from == x { from - half } else { from };
                row.strike = Some(Stroke {
                    x: from..x,
                    y: strike_y,
                });
            }
            row.glyphs.push(GlyphInk {
                font: run.font_id,
                id: glyph.id,
                advance,
                rise: glyph.position.y,
                emoji: glyph.is_emoji,
                byte: start + glyph.index as u32,
            });
        }
    }
    let last_wrap = wraps.last().map_or(px(0.), |boundary| {
        layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix]
            .position
            .x
    });
    let end = layout.width - last_wrap;
    if let Some(from) = background {
        let from = if from == end { from - half } else { from };
        row.backgrounds.push(Chip {
            x: from..end,
            from_before: carried,
            to_next: false,
        });
    }
    let strike_end = first_x + layout.width - last_wrap;
    if let Some(from) = struck {
        let from = if from == strike_end {
            from - half
        } else {
            from
        };
        row.strike = Some(Stroke {
            x: from..strike_end,
            y: strike_y,
        });
    }
    row.width = end;
    rows.push(row);
    rows
}

/// A one-line label, such as a list number, compiled like a row so it
/// paints through the same painter.
pub fn label_ink(line: &LineLayout, line_height: Pixels) -> RowInk {
    line_ink(line, &[], 0, line_height, &[], false, &|_| px(0.)).remove(0)
}

/// The line's decoration runs as GPUI merges them: lengths that tile the
/// line, each inside or outside inline code.
fn decoration_runs(len: usize, start: u32, code: &[Range<u32>]) -> Vec<(usize, bool)> {
    let mut runs = vec![];
    let mut at = 0;
    for span in code {
        let lo = (span.start.saturating_sub(start) as usize).clamp(at, len);
        let hi = (span.end.saturating_sub(start) as usize).clamp(lo, len);
        if lo > at {
            runs.push((lo - at, false));
        }
        if hi > lo {
            runs.push((hi - lo, true));
        }
        at = hi;
    }
    if at < len {
        runs.push((len - at, false));
    }
    runs
}

/// The block's inline-code byte ranges, with touching ranges joined.
fn code_spans(block: &Block) -> Vec<Range<u32>> {
    let mut spans: Vec<Range<u32>> = vec![];
    for (range, set) in block.marks().runs() {
        if !set.contains(Mark::Code) {
            continue;
        }
        match spans.last_mut() {
            Some(last) if last.end == range.start => last.end = range.end,
            _ => spans.push(range),
        }
    }
    spans
}

/// One run per mark run, carrying only the font. Colours and decorations
/// are painted from `RowInk`, so they never reach the shaping.
fn text_runs(block: &Block, style: &BlockStyle) -> Vec<TextRun> {
    let base = TextRun {
        len: 0,
        font: font(match (style.mono, block.kind()) {
            (true, _) => MONO_FONT,
            (false, BlockKind::Heading(_)) => crate::ui::display_face(),
            (false, _) => crate::ui::text_face(),
        }),
        color: black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    // A callout's title is set a little heavier than its body, and a
    // table's header row bold.
    let title_end = match block.kind() {
        BlockKind::Callout(_) => flumen_model::callout_parts(block.text()).0.end,
        BlockKind::Table(table) if table.header => {
            block.text().find('\n').unwrap_or(block.text().len()) as u32
        }
        _ => 0,
    };
    let title_weight = match block.kind() {
        BlockKind::Table(_) => FontWeight::SEMIBOLD,
        _ => FontWeight::SEMIBOLD,
    };
    let runs = block.marks().runs().flat_map(|(range, set)| {
        let cut = title_end.clamp(range.start, range.end);
        [(range.start..cut, set), (cut..range.end, set)]
            .into_iter()
            .filter(|(range, _)| !range.is_empty())
    });
    runs.map(|(range, set)| {
        let mut run = base.clone();
        run.len = (range.end - range.start) as usize;
        run.font.weight = if set.contains(Mark::Bold) {
            FontWeight::BOLD
        } else if range.start < title_end {
            title_weight
        } else {
            style.weight
        };
        if set.contains(Mark::Italic) {
            run.font.style = FontStyle::Italic;
        }
        if set.contains(Mark::Code) {
            run.font.family = MONO_FONT.into();
        }
        run
    })
    .collect()
}

/// Shaped layouts by block, each at the width it was shaped for. An entry
/// is valid while its block's `Rev` and its width are unchanged, so a
/// keystroke reshapes the one block it changed, a box's new width reshapes
/// that box's blocks, and the theme and the IME composition reshape
/// nothing.
#[derive(Default)]
pub struct Cache {
    map: HashMap<BlockId, Shaped>,
    /// Blocks shaped since the cache was made, for `--report-pages`.
    shapes: u64,
}

struct Shaped {
    rev: Rev,
    width: Pixels,
    size: TextSize,
    align: TextAlign,
    layout: Rc<BlockLayout>,
}

impl Cache {
    /// The block's layout in `room`, when it was shaped there for its text
    /// as it is: at the room's width, text size, and alignment.
    pub fn fresh(&self, id: BlockId, rev: Rev, room: Room) -> Option<Rc<BlockLayout>> {
        self.map
            .get(&id)
            .filter(|shaped| {
                shaped.rev == rev
                    && shaped.width == room.width
                    && shaped.size == room.size
                    && shaped.align == room.align
            })
            .map(|shaped| shaped.layout.clone())
    }

    /// The row count of an outdated layout, the best guess for a block
    /// whose text or width changed since.
    pub fn stale_rows(&self, id: BlockId) -> Option<NonZeroUsize> {
        self.map
            .get(&id)
            .and_then(|shaped| NonZeroUsize::new(shaped.layout.rows.len()))
    }

    pub fn shape(
        &mut self,
        block: &Block,
        rev: Rev,
        room: Room,
        window: &Window,
    ) -> Rc<BlockLayout> {
        if let Some(layout) = self.image(block, rev, room) {
            return layout;
        }
        self.shapes += 1;
        self.keep(block, rev, room, shape(block, room, window))
    }

    /// An image block's layout, made with no text system, so it doesn't
    /// count as a shape. `None` for text.
    pub fn image(&mut self, block: &Block, rev: Rev, room: Room) -> Option<Rc<BlockLayout>> {
        let layout = image(block, room)?;
        Some(self.keep(block, rev, room, layout))
    }

    fn keep(
        &mut self,
        block: &Block,
        rev: Rev,
        room: Room,
        layout: BlockLayout,
    ) -> Rc<BlockLayout> {
        let layout = Rc::new(layout);
        let shaped = Shaped {
            rev,
            width: room.width,
            size: room.size,
            align: room.align,
            layout: layout.clone(),
        };
        self.map.insert(block.id(), shaped);
        layout
    }

    pub fn shapes(&self) -> u64 {
        self.shapes
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Drops the layouts of blocks that are gone.
    pub fn retain(&mut self, keep: impl Fn(BlockId) -> bool) {
        self.map.retain(|id, _| keep(*id));
    }
}

/// A guess at a block's rows before it is shaped: an average glyph of half
/// the font size, wrapped at the room's width.
pub fn estimate(block: &Block, room: Room) -> NonZeroUsize {
    let style = room.block_style(block);
    let per_row =
        (f32::from(wrap_width(&style, room.width)) / (f32::from(style.font_size) * 0.5)).max(1.);
    let rows: f32 = block
        .text()
        .split('\n')
        .map(|line| (line.chars().count() as f32 / per_row).ceil().max(1.))
        .sum();
    NonZeroUsize::new(rows as usize).unwrap_or(NonZeroUsize::MIN)
}

fn wrap_width(style: &BlockStyle, width: Pixels) -> Pixels {
    (width - style.inset - style.right).max(px(40.))
}

/// A one-column table of `rows` rows of one line each, every row `band`
/// tall, for tests of how a table pages.
#[cfg(test)]
pub(crate) fn test_table(rows: usize, header: bool, band: Pixels) -> BlockLayout {
    let lines = (0..rows)
        .map(|ix| {
            let at = ix as u32 * 2;
            rows::Row {
                line: ix,
                bytes: at..at + 1,
                stops: vec![(at, px(0.)), (at + 1, px(10.))],
                cells: vec![],
            }
        })
        .collect();
    let style = BlockStyle::of(BlockKind::Table(Table::new(1, header)));
    let mut layout = BlockLayout::from_rows(lines, style);
    layout.table = Some(Box::new(TableRows {
        cols: vec![(px(0.), px(100.))],
        bands: (0..rows)
            .map(|ix| Band {
                rows: ix..ix + 1,
                top: band * ix as f32,
                height: band,
            })
            .collect(),
        header,
        tops: (0..rows).map(|ix| band * ix as f32).collect(),
        cells: (0..rows).map(|ix| (ix, 0)).collect(),
        pad: px(0.),
    }));
    layout
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::rows::line_rows;
    use flumen_model::{Marks, OrderKey, SpaceId};

    #[test]
    fn estimates_wrap_at_half_the_font_size_per_glyph() {
        let block = |kind, text: &str| {
            Block::from_stored(
                BlockId::from_bytes(&[1; 16]).unwrap(),
                SpaceId::from_bytes(&[2; 16]).unwrap(),
                None,
                OrderKey::from_bytes(vec![0x80]).unwrap(),
                kind,
                text.into(),
                Marks::from_spans(text, &[]).unwrap(),
                None,
            )
            .unwrap()
        };
        assert_eq!(
            estimate(&block(BlockKind::Paragraph, &"a".repeat(81)), wide(320.)).get(),
            3,
            "40 glyphs of 8 px per 320 px row, so 81 take 3 rows"
        );
        assert_eq!(
            estimate(&block(BlockKind::Paragraph, ""), wide(320.)).get(),
            1,
            "an empty block is one row"
        );
        assert_eq!(
            estimate(
                &block(BlockKind::Code(flumen_model::CodeLang::Plain), "a\n\nb"),
                wide(320.)
            )
            .get(),
            3,
            "each code line is a row"
        );
    }

    pub(crate) fn picture(width: u32, height: u32, fit: flumen_model::ImageFit) -> Block {
        use std::num::NonZeroU32;
        let image = Image {
            hash: ImageHash::from_bytes([0xab; 32]),
            size: flumen_model::PixelSize {
                width: NonZeroU32::new(width).unwrap(),
                height: NonZeroU32::new(height).unwrap(),
            },
        };
        Block::from_stored(
            BlockId::from_bytes(&[1; 16]).unwrap(),
            SpaceId::from_bytes(&[2; 16]).unwrap(),
            None,
            OrderKey::from_bytes(vec![0x80]).unwrap(),
            BlockKind::Image { image, fit },
            String::new(),
            Marks::default(),
            None,
        )
        .unwrap()
    }

    pub(crate) fn own(width: u16) -> ImageFit {
        ImageFit::Own(flumen_model::ImageWidth::from_stored(width).unwrap())
    }

    const PAGES: Room = Room {
        width: px(642.),
        height: Some(px(971.)),
        size: TextSize::Medium,
        align: TextAlign::Left,
        lead: Lead::None,
    };

    /// A box's room as wide as `width`, with Pages' text.
    fn wide(width: f32) -> Room {
        Room {
            width: px(width),
            height: None,
            ..PAGES
        }
    }

    fn shown(block: &Block, room: Room) -> (f32, f32) {
        let layout = image(block, room).unwrap();
        let size = layout.image().unwrap().size;
        assert_eq!(layout.line_height(), size.height, "the row is the image");
        (size.width.into(), size.height.into())
    }

    #[test]
    fn an_image_row_is_its_shown_width_times_its_aspect() {
        assert_eq!(
            shown(&picture(640, 480, own(320)), PAGES),
            (320., 240.),
            "Pages: its own width"
        );
        assert_eq!(
            shown(&picture(640, 480, ImageFit::Box), wide(500.)),
            (500., 375.),
            "a canvas: its box's width, at any height"
        );
        let layout = image(&picture(640, 480, own(320)), PAGES).unwrap();
        assert_eq!(layout.rows().len(), 1);
        assert_eq!(layout.rows()[0].stops, vec![(0, px(0.))], "one caret stop");
        assert_eq!(layout.line_width(0), px(320.), "the line box is the image");
        assert_eq!(
            layout.style.before,
            BlockStyle::of(BlockKind::Paragraph).before
        );
    }

    #[test]
    fn a_pages_image_stops_at_the_column_and_the_sheet() {
        assert_eq!(
            shown(&picture(1920, 1080, own(1600)), PAGES),
            (642., 361.125),
            "642 wide at most"
        );
        assert_eq!(
            shown(&picture(300, 1200, own(300)), PAGES),
            (242.75, 971.),
            "971 tall at most"
        );
        assert_eq!(
            shown(&picture(16, 4000, own(16)), PAGES).1,
            971.,
            "narrower than its own width when that is too tall"
        );
    }

    #[test]
    fn an_image_is_laid_out_without_shaping_and_cached_by_rev_and_width() {
        let block = picture(640, 480, own(320));
        let mut cache = Cache::default();
        let doc =
            flumen_model::Document::pages(block.space(), vec![block.clone()], vec![]).unwrap();
        let rev = doc.rev();
        let layout = cache.image(&block, rev, PAGES).unwrap();
        assert_eq!(cache.shapes(), 0, "no text system call");
        assert!(Rc::ptr_eq(
            &cache.fresh(block.id(), rev, PAGES).unwrap(),
            &layout
        ));
        assert!(
            cache.fresh(block.id(), rev, wide(300.)).is_none(),
            "another width"
        );
        let text = Block::from_stored(
            BlockId::from_bytes(&[3; 16]).unwrap(),
            SpaceId::from_bytes(&[2; 16]).unwrap(),
            None,
            OrderKey::from_bytes(vec![0x90]).unwrap(),
            BlockKind::Paragraph,
            "a".into(),
            Marks::from_spans("a", &[]).unwrap(),
            None,
        )
        .unwrap();
        assert!(cache.image(&text, rev, PAGES).is_none(), "text is shaped");
    }

    #[test]
    fn a_text_size_scales_every_length_of_a_style_and_keeps_the_rest() {
        let room = |size| Room { size, ..PAGES };
        let code = BlockKind::Code(flumen_model::CodeLang::Plain);
        assert_eq!(room(TextSize::Medium).style(code), BlockStyle::of(code));
        let huge = room(TextSize::Huge).style(BlockKind::Card);
        // A page card's fields set its inset, which the size scales too.
        let card = room(TextSize::Medium).style(BlockKind::Card);
        assert_eq!(huge.font_size, card.font_size * 2.25);
        assert_eq!(huge.line_height, card.line_height * 2.25);
        assert_eq!(
            (huge.inset, huge.right, huge.before, huge.pad),
            (
                card.inset * 2.25,
                card.right * 2.25,
                card.before * 2.25,
                card.pad * 2.25
            )
        );
        assert_eq!(
            (huge.scale, huge.whole, huge.weight),
            (2.25, card.whole, card.weight)
        );
    }

    #[test]
    fn aligned_rows_move_their_caret_stops_by_their_share_of_the_room_left() {
        let rows = || {
            vec![
                row(0, &[(0, 0.), (1, 10.), (2, 40.)]),
                row(1, &[(3, 0.), (4, 100.)]),
            ]
        };
        let mut centred = rows();
        let shifts = align_rows(&mut centred, px(100.), TextAlign::Centre);
        assert_eq!(shifts, vec![px(30.), px(0.)], "a full row stays put");
        assert_eq!(
            centred[0].stops,
            vec![(0, px(30.)), (1, px(40.)), (2, px(70.))]
        );
        let mut right = rows();
        assert_eq!(
            align_rows(&mut right, px(100.), TextAlign::Right)[0],
            px(60.)
        );
        let mut over = rows();
        assert_eq!(
            align_rows(&mut over, px(50.), TextAlign::Right)[1],
            px(0.),
            "a row past the room moves no further left"
        );
        let mut layout = BlockLayout::from_rows(centred, BlockStyle::of(BlockKind::Paragraph));
        layout.shifts = shifts;
        assert_eq!(layout.line_width(0), px(70.));
        assert_eq!(layout.text_width(0), px(40.), "the text's own width");
        assert_eq!(
            layout.offset_at(0, px(0.)).0,
            0,
            "a click left of a row is its start"
        );
    }

    fn row(line: usize, stops: &[(u32, f32)]) -> Row {
        Row {
            line,
            bytes: stops[0].0..stops[stops.len() - 1].0,
            stops: stops.iter().map(|(b, x)| (*b, px(*x))).collect(),
            cells: vec![],
        }
    }

    /// "ab cd" wrapped after "ab ", then a second line "x" as in code.
    fn layout() -> BlockLayout {
        BlockLayout::from_rows(
            vec![
                row(0, &[(0, 0.), (1, 10.), (2, 20.), (3, 30.)]),
                row(0, &[(3, 0.), (4, 10.), (5, 20.)]),
                row(1, &[(6, 0.), (7, 10.)]),
            ],
            BlockStyle::of(BlockKind::Code(flumen_model::CodeLang::Plain)),
        )
    }

    #[test]
    fn a_card_answer_starts_on_the_first_row_of_its_second_line() {
        let rows = layout().rows;
        assert_eq!(
            CardRows::of("ab cd\nx", &rows),
            CardRows {
                blank_question: false,
                answer: Some(AnswerRows {
                    first: 2,
                    blank: false
                }),
            },
            "the wrapped question takes rows 0 and 1"
        );
        let one = [row(0, &[(0, 0.)])];
        assert_eq!(
            CardRows::of("", &one),
            CardRows {
                blank_question: true,
                answer: None
            }
        );
        let two = [row(0, &[(0, 0.), (1, 10.)]), row(1, &[(2, 0.)])];
        assert_eq!(
            CardRows::of("q\n", &two).answer,
            Some(AnswerRows {
                first: 1,
                blank: true
            }),
            "an empty answer line under the divider"
        );
    }

    fn card_layout(text: &str, rows: Vec<Row>) -> BlockLayout {
        let mut layout = BlockLayout::from_rows(rows, BlockStyle::of(BlockKind::Card));
        layout.card = Some(CardRows::of(text, &layout.rows));
        layout
    }

    fn bytes(layout: &BlockLayout) -> Vec<Range<u32>> {
        layout.rows().iter().map(|row| row.bytes.clone()).collect()
    }

    #[test]
    fn a_cloze_card_faces_with_its_own_rows_at_one_height() {
        let mut full = card_layout("{{c1::a}} b", vec![row(0, &[(0, 0.), (11, 50.)])]);
        let question = BlockLayout::from_rows(
            vec![row(0, &[(6, 0.), (13, 40.)])],
            BlockStyle::of(BlockKind::Card),
        );
        let answer = BlockLayout::from_rows(
            vec![
                row(0, &[(6, 0.), (7, 10.)]),
                row(0, &[(7, 0.), (11, 20.)]),
                row(0, &[(11, 0.)]),
                row(0, &[(11, 0.)]),
            ],
            BlockStyle::of(BlockKind::Card),
        );
        full.cloze = Some(Box::new([question, answer]));
        let question = full.box_face(Side::Question).unwrap();
        let answer = full.box_face(Side::Answer).unwrap();
        assert_eq!(question.rows().len(), 6, "as tall as the longer side");
        assert_eq!(answer.rows().len(), 6, "so a flip moves nothing");
        let face = question.face.unwrap();
        assert!(!face.blank && face.side == Side::Question);
        assert_eq!(question.rows()[face.first].bytes, 6..13);
    }

    #[test]
    fn a_box_face_shows_one_side_and_flipping_keeps_its_height() {
        let full = card_layout(
            "ab cd\nx",
            vec![
                row(0, &[(0, 0.), (3, 30.)]),
                row(0, &[(3, 0.), (5, 20.)]),
                row(1, &[(6, 0.), (7, 10.)]),
            ],
        );
        let question = full.box_face(Side::Question).unwrap();
        let answer = full.box_face(Side::Answer).unwrap();
        assert_eq!(
            bytes(&question),
            vec![0..0, 0..3, 3..5, 5..5],
            "the header's row, the question's rows, then the band's"
        );
        assert_eq!(
            bytes(&answer),
            vec![6..6, 6..7, 7..7, 7..7],
            "the answer's row padded to the question's, then the band's"
        );
        assert_eq!(
            question.face,
            Some(FaceRows {
                side: Side::Question,
                first: 1,
                blank: false,
                band: Some(3),
                answer: None,
            })
        );
        assert_eq!(answer.face.unwrap().band, Some(3));
        assert!(question.card.is_none(), "a face is not the editable form");
    }

    #[test]
    fn a_page_face_shows_its_header_the_question_and_its_band_and_turns_to_the_answer() {
        let full = card_layout(
            "ab cd\nx",
            vec![
                row(0, &[(0, 0.), (3, 30.)]),
                row(0, &[(3, 0.), (5, 20.)]),
                row(1, &[(6, 0.), (7, 10.)]),
            ],
        );
        let shut = full.page_face(Side::Question).unwrap();
        let open = full.page_face(Side::Answer).unwrap();
        assert_eq!(
            bytes(&shut),
            vec![0..0, 0..3, 3..5, 5..5],
            "the header's row, the question's rows, then the band's"
        );
        assert_eq!(
            shut.face,
            Some(FaceRows {
                side: Side::Question,
                first: 1,
                blank: false,
                band: Some(3),
                answer: None,
            })
        );
        assert_eq!(
            bytes(&open),
            vec![6..6, 6..7, 7..7],
            "turned over, the answer takes the question's place"
        );
        assert_eq!(
            open.face,
            Some(FaceRows {
                side: Side::Answer,
                first: 1,
                blank: false,
                band: Some(2),
                answer: None,
            })
        );
        let empty = card_layout("q", vec![row(0, &[(0, 0.), (1, 10.)])]);
        let open = empty.page_face(Side::Answer).unwrap();
        assert_eq!(open.rows().len(), 3, "an empty answer still takes its row");
        assert!(open.face.unwrap().blank, "and says it has none yet");
    }

    #[test]
    fn a_face_is_as_tall_as_its_longer_side() {
        let rows = (0..5)
            .map(|k| row(k, &[(k as u32 * 2, 0.), (k as u32 * 2 + 1, 10.)]))
            .collect();
        let full = card_layout("a\nb\nc\nd\ne", rows);
        assert_eq!(full.box_face(Side::Question).unwrap().rows().len(), 6);
        assert_eq!(full.box_face(Side::Answer).unwrap().rows().len(), 6);
    }

    #[test]
    fn a_face_with_no_answer_yet_is_blank_on_its_answer_side() {
        let full = card_layout("q", vec![row(0, &[(0, 0.), (1, 10.)])]);
        let answer = full.box_face(Side::Answer).unwrap();
        assert!(answer.face.unwrap().blank);
        assert_eq!(answer.rows().len(), 3);
        assert!(
            answer.rows().iter().all(|row| row.bytes == (1..1)),
            "no row claims text the card doesn't have"
        );
        let typed = card_layout(
            "q\n",
            vec![row(0, &[(0, 0.), (1, 10.)]), row(1, &[(2, 0.)])],
        );
        assert!(typed.box_face(Side::Answer).unwrap().face.unwrap().blank);
        assert!(!typed.box_face(Side::Question).unwrap().face.unwrap().blank);
    }

    #[test]
    fn only_a_card_in_its_editable_form_has_a_face() {
        assert!(layout().box_face(Side::Question).is_none());
        let full = card_layout("q", vec![row(0, &[(0, 0.), (1, 10.)])]);
        let face = full.box_face(Side::Question).unwrap();
        assert!(face.box_face(Side::Answer).is_none(), "a face of a face");
    }

    #[test]
    fn a_wrap_offset_belongs_to_the_later_row_unless_upstream() {
        let layout = layout();
        assert_eq!(layout.row_of(3, Affinity::Downstream), 1, "start of row 1");
        assert_eq!(layout.row_of(3, Affinity::Upstream), 0, "end of row 0");
        assert_eq!(
            layout.row_of(6, Affinity::Upstream),
            2,
            "a hard line break has no upstream side"
        );
        assert_eq!(layout.row_of(5, Affinity::Downstream), 1, "end of line 0");
        assert_eq!(layout.row_of(7, Affinity::Downstream), 2, "end of block");
    }

    #[test]
    fn x_and_offset_map_through_the_row_stops() {
        let layout = layout();
        assert_eq!(layout.x_for(1, 4), px(10.), "inside a row");
        assert_eq!(layout.x_for(0, 3), px(30.), "row end");
        assert_eq!(
            layout.offset_at(0, px(14.)),
            (1, Affinity::Downstream),
            "nearest stop"
        );
        assert_eq!(
            layout.offset_at(0, px(90.)),
            (3, Affinity::Upstream),
            "past a wrapped row's end stays on it"
        );
        assert_eq!(
            layout.offset_at(1, px(90.)),
            (5, Affinity::Downstream),
            "past the line's end"
        );
    }

    /// "abcdef" shaped as two runs, "ab" in font 1 and "cdef" in font 2,
    /// ten pixels a glyph, wrapped before "d". Ascent 12 and descent 4 in a
    /// 26 px line put the baseline 17 px down.
    fn line() -> (LineLayout, Vec<WrapBoundary>) {
        let glyph = |index: usize| gpui::ShapedGlyph {
            id: GlyphId(index as u32 + 100),
            position: gpui::point(px(10. * index as f32), px(0.)),
            index,
            is_emoji: index == 5,
        };
        let layout = LineLayout {
            font_size: px(16.),
            width: px(60.),
            ascent: px(12.),
            descent: px(4.),
            runs: vec![
                gpui::ShapedRun {
                    font_id: FontId(1),
                    glyphs: (0..2).map(glyph).collect(),
                },
                gpui::ShapedRun {
                    font_id: FontId(2),
                    glyphs: (2..6).map(glyph).collect(),
                },
            ],
            len: 6,
        };
        (
            layout,
            vec![WrapBoundary {
                run_ix: 1,
                glyph_ix: 1,
            }],
        )
    }

    fn ink(code: &[Range<u32>], strike: bool) -> Vec<RowInk> {
        let (layout, wraps) = line();
        line_ink(&layout, &wraps, 0, px(26.), code, strike, &|_| px(8.))
    }

    #[test]
    fn each_glyph_paints_on_the_row_it_wraps_into() {
        let rows = ink(&[], false);
        let glyphs: Vec<Vec<(usize, u32, f32, bool)>> = rows
            .iter()
            .map(|row| {
                row.glyphs
                    .iter()
                    .map(|g| (g.font.0, g.id.0, f32::from(g.advance), g.emoji))
                    .collect()
            })
            .collect();
        assert_eq!(
            glyphs,
            vec![
                vec![
                    (1, 100, 0., false),
                    (1, 101, 10., false),
                    (2, 102, 10., false)
                ],
                vec![
                    (2, 103, 0., false),
                    (2, 104, 10., false),
                    (2, 105, 10., true)
                ],
            ],
            "advances run across fonts and restart at the wrap"
        );
        let edges: Vec<(f32, f32)> = rows
            .iter()
            .map(|row| (row.width.into(), row.baseline.into()))
            .collect();
        assert_eq!(edges, vec![(30., 17.), (30., 17.)]);
        let (layout, wraps) = line();
        let stops: Vec<Range<u32>> = line_rows(&layout, &wraps, 0, 7)
            .iter()
            .map(|row| row.bytes.clone())
            .collect();
        assert_eq!(stops, vec![7..10, 10..13], "rows from a line at byte 7");
    }

    #[test]
    fn each_glyph_knows_the_byte_of_the_block_it_comes_from() {
        let (layout, wraps) = line();
        let bytes: Vec<Vec<u32>> = line_ink(&layout, &wraps, 7, px(26.), &[], false, &|_| px(8.))
            .iter()
            .map(|row| row.glyphs.iter().map(|g| g.byte).collect())
            .collect();
        assert_eq!(
            bytes,
            vec![vec![7, 8, 9], vec![10, 11, 12]],
            "a line that starts at byte 7, wrapped before its fourth glyph"
        );
    }

    #[test]
    fn code_backgrounds_end_at_a_wrap_and_at_the_mark_end() {
        let code: Vec<Vec<(f32, f32, bool, bool)>> = ink(&[Range { start: 1, end: 5 }], false)
            .iter()
            .map(|row| {
                row.backgrounds
                    .iter()
                    .map(|c| (c.x.start.into(), c.x.end.into(), c.from_before, c.to_next))
                    .collect()
            })
            .collect();
        assert_eq!(
            code,
            vec![vec![(10., 30., false, true)], vec![(0., 20., true, false)]],
            "a wrapped chip is square where it wraps"
        );
    }

    #[test]
    fn an_empty_code_background_at_a_wrap_grows_left_by_half_a_glyph() {
        let (mut layout, wraps) = line();
        layout.runs[1].glyphs[1].position.x = px(20.);
        let rows = line_ink(
            &layout,
            &wraps,
            0,
            px(26.),
            &[Range { start: 2, end: 3 }],
            false,
            &|_| px(8.),
        );
        let code: Vec<(f32, f32)> = rows[0]
            .backgrounds
            .iter()
            .map(|c| (c.x.start.into(), c.x.end.into()))
            .collect();
        assert_eq!(
            code,
            vec![(16., 20.)],
            "\"c\" has no width before the wrap, as GPUI paints it"
        );
    }

    #[test]
    fn a_done_item_strikes_each_row_to_its_end() {
        let strikes: Vec<Option<(f32, f32, f32)>> = ink(&[], true)
            .iter()
            .map(|row| {
                row.strike
                    .as_ref()
                    .map(|s| (s.x.start.into(), s.x.end.into(), s.y.into()))
            })
            .collect();
        assert_eq!(
            strikes,
            vec![Some((0., 30., 11.5)), Some((0., 30., 11.5))],
            "halfway between the baseline and half the ascent above it"
        );
        assert_eq!(ink(&[], false)[0].strike, None);
    }

    /// A table of two bands: the first's left cell wraps to two lines and
    /// its right cell has one; the second has a line in each cell.
    fn table_layout() -> BlockLayout {
        let row = |line: usize, bytes: std::ops::Range<u32>, x: f32| Row {
            line,
            stops: vec![(bytes.start, px(x)), (bytes.end, px(x + 20.))],
            bytes,
            cells: vec![],
        };
        let style = BlockStyle::of(BlockKind::Paragraph);
        let mut layout = BlockLayout::from_rows(
            vec![
                row(0, 0..4, 10.),
                row(0, 4..8, 10.),
                row(1, 9..12, 110.),
                row(2, 13..15, 10.),
                row(3, 16..18, 110.),
            ],
            style,
        );
        let pad = TABLE_PAD_Y;
        let line = style.line_height;
        let first = line * 2. + pad * 2.;
        layout.table = Some(Box::new(TableRows {
            cols: vec![(px(0.), px(100.)), (px(100.), px(100.))],
            bands: vec![
                Band {
                    rows: 0..3,
                    top: px(0.),
                    height: first,
                },
                Band {
                    rows: 3..5,
                    top: first,
                    height: line + pad * 2.,
                },
            ],
            header: true,
            tops: vec![pad, pad + line, pad, first + pad, first + pad],
            cells: vec![(0, 0), (0, 0), (0, 1), (1, 0), (1, 1)],
            pad,
        }));
        layout
    }

    #[test]
    fn a_table_breaks_between_its_rows_and_each_is_as_tall_as_its_tallest_cell() {
        let layout = table_layout();
        let line = layout.line_height();
        let units = layout.units();
        assert_eq!(units.len(), 2, "one unit per table row");
        assert_eq!(units[0], (0..3, line * 2. + TABLE_PAD_Y * 2.));
        assert_eq!(layout.span(3..5), line + TABLE_PAD_Y * 2.);
        assert_eq!(
            layout.row_offset(3, 4),
            TABLE_PAD_Y,
            "a piece starts at its band"
        );
        assert_eq!(layout.row_offset(0, 1), TABLE_PAD_Y + line);
    }

    #[test]
    fn a_point_in_a_table_finds_its_cell_and_up_and_down_keep_the_column() {
        let layout = table_layout();
        let line = layout.line_height();
        assert_eq!(
            layout.row_near(0..5, TABLE_PAD_Y + line + px(2.), px(20.)),
            1
        );
        assert_eq!(
            layout.row_near(0..5, TABLE_PAD_Y + line + px(2.), px(150.)),
            2,
            "a short cell's last line"
        );
        assert_eq!(layout.row_near(0..5, line * 3., px(150.)), 4);
        assert_eq!(
            layout.row_step(0, true, px(20.)),
            Some(1),
            "the next line in its cell"
        );
        assert_eq!(layout.row_step(1, true, px(20.)), Some(3), "the cell below");
        assert_eq!(layout.row_step(2, true, px(150.)), Some(4));
        assert_eq!(layout.row_step(4, true, px(150.)), None, "past the table");
        assert_eq!(
            layout.row_step(3, false, px(20.)),
            Some(1),
            "the cell above's last line"
        );
        assert_eq!(layout.edge_row(true, px(150.)), 4);
        assert_eq!(layout.edge_row(false, px(150.)), 2);
    }

    #[test]
    fn columns_that_fit_keep_their_width_and_the_rest_share_what_is_left() {
        let wants = [px(50.), px(400.), px(300.)];
        assert_eq!(shared_widths(&wants, px(800.)), wants.to_vec(), "all fit");
        assert_eq!(
            shared_widths(&wants, px(450.)),
            vec![px(50.), px(200.), px(200.)]
        );
    }
}
