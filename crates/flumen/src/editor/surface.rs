//! Where block rows go, on A4 sheets or in a canvas's text boxes, and the
//! one mapping from page units to the window. Nothing outside this file
//! knows the sheet size, the margins, the gap, the desk, how a box stacks
//! its blocks, or how the zoom maps. Canvas units are page units.

use crate::i18n::{tr, trc, tx};
use std::cell::OnceCell;
use std::collections::HashMap;
use std::fmt;
use std::num::NonZeroUsize;
use std::ops::{Range, RangeInclusive};
use std::rc::Rc;
use std::time::{Duration, Instant};

use flumen_model::{
    BlockId, BlockKind, BoxFill, BoxFrame, BoxHolds, BoxId, BoxSide, BoxText, GradientDir,
    ImageHash, Marker, TagColor, TextBox, Tint, Viewport, box_pad,
};
use gpui::{
    Background, BorderStyle, Bounds, ContentMask, Corners, Edges, Hsla, Path, PathVertex, Pixels,
    Point, ShapedLine, SharedString, Size, TextRun, Window, black, fill, font, point, px, quad,
    size, transparent_black,
};

use super::card_face::{self, FacePiece};
use super::connect::{Drawn, LinePaint};
use super::image::ImagePaint;
use super::layout::{
    Affinity, BlockLayout, BlockStyle, FACE_IMAGE_ROWS, Lead, Room, RowInk, label_ink,
};
use super::painter::{self, Ink, Place};
use crate::highlight::Span;
use crate::motion;
use crate::platform::UI_FONT;
use crate::report::{CardFaceLine, CardPieceLine, PartShown};
use crate::theme::Theme;

/// Screen pixels, so the caret stays visible on a shrunk page.
const CARET_WIDTH: Pixels = px(1.5);
/// Vim's block caret is this much of its line's height wide, the same
/// over every character, as a terminal's is.
const BLOCK_CARET: f32 = 0.42;
const CHECKBOX: Pixels = px(16.);
/// How far a selection reaches past a row it continues from, so a selected
/// line break or empty block shows.
const BREAK_WIDTH: Pixels = px(6.);
pub(super) const PANEL_RADIUS: Pixels = px(6.);
/// A card's Q and A, in the card's left inset.
pub(super) const CARD_LETTER_SIZE: Pixels = px(12.);
pub(super) const CARD_LETTER_X: Pixels = px(12.);
/// How wide the coloured strip down a card's left edge is.
const CARD_EDGE: Pixels = px(4.);
/// The least desk that shows left and right of the sheet, in screen pixels.
const DESK_SIDE: Pixels = px(16.);
/// How thick the line is that shows where a dragged image lands, in page
/// units.
const IMAGE_DROP_LINE: Pixels = px(3.);
/// The row the note's name takes on the first sheet, and the room under it
/// above the text, in page units.
pub const HEAD_ROW: Pixels = px(32.);
const HEAD_GAP: Pixels = px(14.);
/// The zoom moves in steps of 1/40, so a resize drag rasterizes glyphs at a
/// bounded set of sizes.
const ZOOM_STEPS: f32 = 40.;
/// Room kept between a revealed caret and the viewport edge, in screen
/// pixels.
const REVEAL_MARGIN: Pixels = px(24.);
/// A canvas zooms in steps of 2^(1/8), about 9% apart: 2^(k/8) for each k
/// here, from the first step above 10% to 400%.
const CANVAS_STEPS: RangeInclusive<i32> = -26..=16;
/// A card's corner radius, in canvas units, so its corners scale with the
/// zoom.
pub const CARD_RADIUS: Pixels = px(10.);
/// How strongly a card's border colour tints it when it has no background.
pub const CARD_TINT_ALPHA: f32 = 0.13;
/// How strong a tinted card box's line is: its hue at about half.
pub const CARD_LINE_ALPHA: f32 = 0.5;
/// Where each side's connection handle sits outside a box, in screen pixels:
/// the same on every side, past the reach of its resize handles.
const CONNECTOR_TOP: Pixels = px(19.);
const CONNECTOR_RIGHT: Pixels = px(19.);
const CONNECTOR_OTHER: Pixels = px(19.);
/// How wide a handle is drawn, and how far around it a press takes it.
const CONNECTOR_SIZE: Pixels = px(9.);
const CONNECTOR_REACH: Pixels = px(9.);
/// A connection's label, in canvas units.
pub(super) const LINE_LABEL_SIZE: Pixels = px(16.);
pub(super) const LINE_LABEL_HEIGHT: Pixels = px(26.);
pub(super) const LINE_LABEL_PAD: Pixels = px(6.);
/// How strongly a box's background colour shows under its text, so the
/// text stays easy to read on any colour of the palette.
pub const BOX_FILL_ALPHA: f32 = 0.22;
/// How strongly a frame's solid fill shows under what it holds.
pub const FRAME_FILL_ALPHA: f32 = 0.12;
/// How faintly a coloured frame with no fill tints what it holds, and how
/// strongly its colour shows under its title's tab.
pub const FRAME_TINT_ALPHA: f32 = 0.06;
pub const FRAME_TAB_ALPHA: f32 = 0.24;
/// A frame title's tab's corner radius, in page units.
pub const FRAME_TAB_RADIUS: Pixels = px(6.);
/// A frame's title, in page units: its size, and how far its band of
/// `LINE_LABEL_HEIGHT` sits above the frame's top edge.
pub const FRAME_TITLE_SIZE: Pixels = px(13.);
pub const FRAME_TITLE_GAP: Pixels = px(2.);
/// A frame's corner radius, in page units.
pub const FRAME_RADIUS: Pixels = px(8.);

/// What paints a fill of `size` running from `from` into `to` the way
/// `dir` says, as CSS's `linear-gradient` does.
pub fn gradient(dir: GradientDir, size: [f32; 2], from: Hsla, to: Hsla) -> Background {
    gpui::linear_gradient(
        dir.degrees(size),
        gpui::linear_color_stop(from, 0.),
        gpui::linear_color_stop(to, 1.),
    )
}

/// What paints under a box's text, on its `outline`.
pub fn box_background(fill: BoxFill, outline: Bounds<Pixels>, theme: &Theme) -> Background {
    let color = |tint: Tint| theme.tint(tint).opacity(BOX_FILL_ALPHA);
    let size = [outline.size.width, outline.size.height].map(f32::from);
    match fill.gradient {
        Some((to, dir)) => gradient(dir, size, color(fill.color), color(to)),
        None => color(fill.color).into(),
    }
}

/// What tints a card over its own fill, on its `outline`: its background
/// when it has one, as a plain box's paints, else its border's colour
/// faintly, else nothing.
pub fn card_tint(
    border: Option<Tint>,
    fill: Option<BoxFill>,
    outline: Bounds<Pixels>,
    theme: &Theme,
) -> Option<Background> {
    match (fill, border) {
        (Some(fill), _) => Some(box_background(fill, outline, theme)),
        (None, Some(tint)) => Some(theme.tint(tint).opacity(CARD_TINT_ALPHA).into()),
        (None, None) => None,
    }
}

/// The faint tint inside a frame with no fill whose edge has a colour of
/// its own; none for a frame in the text's colour.
pub fn frame_tint(look: flumen_model::Look, theme: &Theme) -> Option<Background> {
    let coloured = !matches!(
        look.stroke,
        flumen_model::InkColor::Ink | flumen_model::InkColor::Tint(Tint::Text)
    );
    let alpha = f32::from(look.opacity) / 100.;
    coloured.then(|| {
        theme
            .ink(look.stroke)
            .opacity(alpha * FRAME_TINT_ALPHA)
            .into()
    })
}

/// A frame as the canvas paints it, under everything else: its rectangle
/// in page units, its edge and fill, and its title over its top-left corner.
#[derive(Clone, PartialEq, Debug)]
pub struct FramePaint {
    pub rect: Bounds<Pixels>,
    pub title: SharedString,
    pub edge: Hsla,
    pub fill: Option<Background>,
    /// The title's field is open over it, so it doesn't paint.
    pub renaming: bool,
}

/// Where a frame's title band sits, in page units, for a title `wide`.
pub fn frame_title_band(rect: Bounds<Pixels>, wide: Pixels) -> Bounds<Pixels> {
    Bounds::new(
        point(
            rect.left(),
            rect.top() - LINE_LABEL_HEIGHT - FRAME_TITLE_GAP,
        ),
        size(wide + LINE_LABEL_PAD * 2., LINE_LABEL_HEIGHT),
    )
}
/// How far either side of a text box's left or right edge a press takes
/// that edge, in screen pixels, so it is as easy to grab at any zoom.
const HANDLE_REACH: Pixels = px(5.);
/// How far into the text an edge reaches, in screen pixels.
const HANDLE_INSIDE: Pixels = px(2.);
/// The square handles on a held box's corners and sides, in screen pixels.
const BOX_HANDLE: Pixels = px(8.);
/// An image's corner handle on Pages and on a canvas alike, in screen
/// pixels: the square painted on its bottom-right corner, and the larger
/// square centred there where a press takes it.
const IMAGE_HANDLE: Pixels = px(12.);
const IMAGE_HANDLE_REACH: Pixels = px(16.);
/// How far the box around a selection reaches past what it holds, in
/// canvas units.
const GROUP_PAD: Pixels = px(8.);
/// How far a canvas reaches from its origin in every direction, in canvas
/// units. Panning stops there.
const CANVAS_EDGE: f32 = 1_000_000.;
/// A new canvas opens at 100% with its origin this far in from the view's
/// top-left corner.
const NEW_CANVAS_INSET: f32 = 40.;
/// Below this zoom a canvas paints each row of text as a bar, since glyphs
/// smaller than about 6 px can't be read.
const BARS_BELOW: f32 = super::ink::FAR_BELOW;

/// A sheet and its margins, in page units: 1 unit is 1 CSS px at 96 dpi.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Paper {
    size: Size<Pixels>,
    /// The same on all four sides.
    margin: Pixels,
    /// Desk between two sheets.
    gap: Pixels,
    /// Desk above the first sheet and below the last.
    desk: Pixels,
    /// Room at the top of the first sheet's text for a named note's name.
    head: Pixels,
    /// Extra room below the note page's title for what sits under it: its
    /// head row of tags, and a named note's details line under that.
    tags: Pixels,
    /// Above the first sheet's head: the top margin on A4, and on a flowing
    /// page the room the pane's floating controls keep.
    top: Pixels,
    /// A note page as the app shows it: one borderless sheet as wide as the
    /// pane and as long as its text, never less than the pane, with the
    /// text in a centred column. A4 sheets are for export.
    flow: bool,
    /// A flowing sheet's least height: the pane's.
    least: Pixels,
}

/// 210 x 297 mm with 20 mm margins, rounded to whole units.
const A4: Paper = Paper {
    size: Size {
        width: px(794.),
        height: px(1123.),
    },
    margin: px(76.),
    gap: px(24.),
    // 12 above the first sheet. A named note adds `HEAD_ROOM`.
    desk: px(12.),
    head: px(0.),
    tags: px(0.),
    top: px(76.),
    flow: false,
    least: px(0.),
};

/// A flowing page's text column at its widest, as in the design.
pub const FLOW_TEXT: Pixels = px(720.);
/// A flowing page's side margins: this share of the pane, and at least
/// `FLOW_SIDE_LEAST`.
const FLOW_SIDE: f32 = 0.065;
const FLOW_SIDE_LEAST: Pixels = px(24.);
/// The narrowest a flowing sheet gets, in page units; a narrower pane
/// shows its left part.
const FLOW_NARROWEST: Pixels = px(240.);
/// The title's row on a flowing page.
pub const FLOW_TITLE_ROW: Pixels = px(super::FLOW_TITLE_ROW_PX);
/// From the title's row to its tags' row of chips, `+` and `v`.
pub const FLOW_META_TOP: Pixels = px(14.);
/// One line of chips, and each further line with the gap above it.
pub const FLOW_META_LINE: Pixels = px(26.);
pub const FLOW_META_WRAP: Pixels = px(30.);
/// From the chips to the line under the head, and from that line to the
/// first line of text.
pub const FLOW_RULE_ABOVE: Pixels = px(21.);
pub const FLOW_RULE_BELOW: Pixels = px(22.);
/// Room under the last line, so it scrolls clear of the Dock.
const FLOW_FOOT: Pixels = px(150.);
/// Where a flowing page's title row starts, under one row of the pane's
/// floating controls.
pub const FLOW_HEAD_TOP: Pixels = px(60.);

/// The room a named note's heading takes above its first line, so the
/// first line starts about 150 down a 1280 x 800 window. A note still named
/// after its first line shows only its name, in the top margin.
#[cfg(test)]
const HEAD_ROOM: Pixels = px(26.);
/// Extra room below the note page's title for its head row when the note
/// carries tags, so the tags never overlap the first line of text.
#[cfg(test)]
pub const TAGS_ROOM: Pixels = px(28.);
/// Each further line the head row's tags wrap to: a tag's height and the
/// gap above it.
#[cfg(test)]
const TAG_LINE: Pixels = px(29.);
/// The most lines of tags the first sheet keeps room for; more overlap.
const MOST_HEAD_ROWS: usize = 6;
/// A named note's details line, under its tags or, with none, under its
/// title: the line and the gap above it.
pub const DETAILS_ROOM: Pixels = px(28.);

impl Paper {
    fn top(&self, page: usize) -> Pixels {
        self.desk + (self.size.height + self.gap) * page as f32
    }

    fn content_top(&self, page: usize) -> Pixels {
        let head = if page == 0 {
            self.head + self.tags
        } else {
            px(0.)
        };
        self.top(page) + self.top + head
    }

    fn content_bottom(&self, page: usize) -> Pixels {
        if self.flow {
            return px(f32::MAX / 4.);
        }
        self.top(page) + self.size.height - self.margin
    }

    fn text_width(&self) -> Pixels {
        self.size.width - self.margin * 2.
    }

    fn sheet(&self, page: usize) -> Bounds<Pixels> {
        Bounds::new(point(px(0.), self.top(page)), self.size)
    }

    /// The page whose sheet, or the gap below it, holds `y`.
    fn page_at(&self, y: Pixels, pages: usize) -> usize {
        let page = ((y - self.desk) / (self.size.height + self.gap)).floor();
        (page.max(0.) as usize).min(pages.saturating_sub(1))
    }

    /// The page whose sheet holds `y`, or the page after the gap that
    /// holds it.
    fn page_or_next(&self, y: Pixels, pages: usize) -> usize {
        self.page_at(y + self.gap, pages)
    }
}

pub struct Surface {
    paper: Paper,
}

impl Surface {
    pub fn a4() -> Surface {
        Surface { paper: A4 }
    }

    /// A4, with room on the first sheet for the heading when the note is
    /// named.
    #[cfg(test)]
    pub fn a4_named(named: bool) -> Surface {
        Self::a4_headed(named, 0)
    }

    /// A4, with room on the first sheet for the heading when the note is
    /// named, for its head row of tags below it, `tag_rows` lines of them,
    /// 0 when the note carries none, and for a named note's details line
    /// under those.
    /// A note page as the app shows it: one borderless sheet `pane` wide
    /// at `zoom`, its text in a column up to `FLOW_TEXT` wide in the middle,
    /// under the head: the title row `head_top` down, its row of chips,
    /// `tag_rows` lines of them, the details line when `details` shows it,
    /// and the line under the head.
    pub fn flowing(
        pane: Size<Pixels>,
        zoom: f32,
        head_top: Pixels,
        title_lines: usize,
        tag_rows: usize,
        details: bool,
    ) -> Surface {
        let zoom = clamp_page_zoom(zoom);
        let width = (pane.width / zoom).max(FLOW_NARROWEST);
        let side = (width * FLOW_SIDE).max(FLOW_SIDE_LEAST);
        let text = (width - side * 2.).min(FLOW_TEXT).max(px(120.));
        let rows = tag_rows.clamp(1, MOST_HEAD_ROWS);
        let tags = FLOW_META_TOP
            + FLOW_META_LINE
            + FLOW_META_WRAP * (rows - 1) as f32
            + if details { DETAILS_ROOM } else { px(0.) }
            + FLOW_RULE_ABOVE
            + px(1.)
            + FLOW_RULE_BELOW;
        Surface {
            paper: Paper {
                size: Size {
                    width,
                    height: px(f32::MAX / 4.),
                },
                margin: ((width - text) / 2.).max(px(0.)),
                gap: px(0.),
                desk: px(0.),
                head: FLOW_TITLE_ROW * title_lines.max(1) as f32,
                tags,
                top: head_top,
                flow: true,
                least: pane.height / zoom,
            },
        }
    }

    #[cfg(test)]
    pub fn a4_headed(named: bool, tag_rows: usize) -> Surface {
        let head = if named { HEAD_ROOM } else { px(0.) };
        let tags = match tag_rows.min(MOST_HEAD_ROWS) {
            0 => px(0.),
            rows => TAGS_ROOM + TAG_LINE * (rows - 1) as f32,
        };
        let details = if named { DETAILS_ROOM } else { px(0.) };
        Surface {
            paper: Paper {
                head,
                tags: tags + details,
                ..A4
            },
        }
    }

    /// What every block is laid out in: the text's width, and the height
    /// of the first sheet's text, under a named note's name and its tags,
    /// which no image grows past, so an image first in the note fits there.
    pub fn room(&self) -> Room {
        let paper = &self.paper;
        if paper.flow {
            // An image is held to an A4 sheet's text height, whatever the
            // head, so the room only changes with the column's width.
            return Room {
                width: paper.text_width(),
                height: Some(A4.size.height - A4.margin * 2.),
                size: Default::default(),
                align: Default::default(),
                lead: Default::default(),
            };
        }
        Room {
            width: paper.text_width(),
            height: Some(paper.size.height - paper.margin * 2. - paper.head - paper.tags),
            size: Default::default(),
            align: Default::default(),
            lead: Default::default(),
        }
    }

    /// The mapping for a viewport at the zoom that fits it, at the top.
    #[cfg(test)]
    pub fn view(&self, viewport: Bounds<Pixels>) -> ViewMap {
        self.view_at(viewport, fit_zoom(viewport.size.width), px(0.))
    }

    /// The mapping for a viewport at a note page's own zoom, at the top.
    /// The sheet sits centred while it fits with `DESK_SIDE` on both sides.
    /// A narrower viewport shows part of the sheet from page x `left`, held
    /// to the desk either side, so it scrolls sideways and never shrinks.
    pub fn view_at(&self, viewport: Bounds<Pixels>, zoom: f32, left: Pixels) -> ViewMap {
        let zoom = clamp_page_zoom(zoom);
        let width = self.paper.size.width;
        let span = viewport.size.width / zoom;
        let side = DESK_SIDE / zoom;
        let across = if self.paper.flow {
            match span >= width {
                true => Across::Centred(width),
                false => Across::Left(left.clamp(px(0.), width - span)),
            }
        } else if span >= width + side * 2. {
            Across::Centred(width)
        } else {
            Across::Left(left.clamp(-side, width + side - span))
        };
        ViewMap {
            viewport,
            zoom,
            text_zoom: zoom,
            across,
            top: px(0.),
        }
    }

    /// What `view` shows across, in page units, while its sheet is wider
    /// than its pane: the sheet with `DESK_SIDE` either side, and the part
    /// in view, as `view_at` holds it. `None` while the sheet is centred.
    pub fn across(&self, view: &ViewMap) -> Option<crate::sideways::Across> {
        let left = view.left_edge()?;
        let side = match self.paper.flow {
            true => px(0.),
            false => DESK_SIDE / view.zoom,
        };
        Some(crate::sideways::Across {
            from: f32::from(-side),
            to: f32::from(self.paper.size.width + side),
            left: f32::from(left),
            span: f32::from(view.viewport.size.width / view.zoom),
        })
    }

    /// Breaks every block's rows onto sheets, line by line. A row fits when
    /// its line box fits, plus `before` and `pad` when it is the block's
    /// first row and `pad` when it is the last. `before` collapses at a
    /// sheet top. A card that doesn't fit what is left of a sheet starts on
    /// the next one, so only a card taller than a whole sheet is cut.
    pub fn place(&self, blocks: Vec<Placed>) -> Frame {
        let paper = self.paper;
        let mut pieces = Vec::with_capacity(blocks.len() + blocks.len() / 4);
        let mut page = 0;
        let mut y = paper.content_top(0);
        let mut at_top = true;
        let mut frontier = None;
        for (ix, placed) in blocks.iter().enumerate() {
            if frontier.is_none() && matches!(placed.metrics, Metrics::Estimated { .. }) {
                frontier = Some((ix, y));
            }
            let count = placed.rows();
            // The heading the head's title stands for takes no room, and
            // the block after it starts as at a sheet's top.
            if placed.spare {
                pieces.push(Piece {
                    block: ix,
                    page,
                    rows: 0..count,
                    origin: point(paper.margin, y),
                });
                continue;
            }
            let style = placed.style();
            let units = placed.units();
            let header = placed.repeated_header();
            let tall = style.pad * 2. + units.iter().map(|(_, h)| *h).sum::<Pixels>();
            if style.whole && !at_top && y + style.before + tall > paper.content_bottom(page) {
                page += 1;
                y = paper.content_top(page);
                at_top = true;
            }
            let mut start = 0;
            let mut top = None;
            for (rows, height) in units {
                let row = rows.start;
                let mut above = if row == 0 {
                    (if at_top { px(0.) } else { style.before }) + style.pad
                } else {
                    px(0.)
                };
                let below = if rows.end == count { style.pad } else { px(0.) };
                if !at_top && y + above + height + below > paper.content_bottom(page) {
                    if let Some(origin) = top.take() {
                        pieces.push(Piece {
                            block: ix,
                            page,
                            rows: start..row,
                            origin,
                        });
                    }
                    page += 1;
                    y = paper.content_top(page);
                    start = row;
                    // A table's header paints again at the sheet's top,
                    // over the rows that go on there.
                    above = match (row, header) {
                        (0, _) => style.pad,
                        (_, Some(header)) => header,
                        _ => px(0.),
                    };
                }
                y += above;
                top.get_or_insert(point(paper.margin, y));
                y += height + below;
                at_top = false;
            }
            if let Some(origin) = top {
                pieces.push(Piece {
                    block: ix,
                    page,
                    rows: start..count,
                    origin,
                });
            }
        }
        let pages = page + 1;
        let mut paper = paper;
        if paper.flow {
            // One sheet, as long as its text and the room under it, and
            // never shorter than the pane.
            paper.size.height = (y + FLOW_FOOT).max(paper.least);
        }
        Frame {
            blocks,
            pieces,
            index: OnceCell::new(),
            ground: Ground::Sheets(Sheets {
                paper,
                pages,
                height: paper.top(pages - 1) + paper.size.height + paper.desk,
                frontier,
            }),
        }
    }
}

/// A text box where a frame shows it, which a move or a resize in
/// progress changes from where it is stored.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shown {
    pub id: BoxId,
    pub seq: u64,
    pub origin: [f32; 2],
    pub width: f32,
    pub border: Option<Tint>,
    pub fill: Option<BoxFill>,
    pub text: BoxText,
    /// What it is set to: a card or plain. A box on a PDF shows plain.
    pub frame: BoxFrame,
    /// The least height its text's rectangle keeps, when it has one.
    pub min_height: Option<f32>,
}

impl From<&TextBox> for Shown {
    fn from(textbox: &TextBox) -> Shown {
        Shown {
            id: textbox.id(),
            seq: textbox.seq(),
            origin: textbox.origin(),
            width: textbox.width(),
            border: textbox.border(),
            fill: textbox.fill(),
            text: textbox.text(),
            frame: textbox.frame(),
            min_height: textbox.min_height(),
        }
    }
}

/// `shown` as a note of `layout` shows it: a box on a PDF sits on the
/// page's own paper, and a shape's `label` on its shape, so each paints
/// plain whatever it is set to.
pub fn shown_on(shown: Shown, layout: flumen_model::Layout, label: bool) -> Shown {
    match layout == flumen_model::Layout::Pdf || label {
        true => Shown {
            frame: BoxFrame::Plain,
            ..shown
        },
        false => shown,
    }
}

impl Shown {
    /// What its blocks are laid out in.
    pub fn room(&self) -> Room {
        box_room(px(self.width), self.text)
    }
}

/// Places each box's blocks as one column at the box's origin, as a sheet
/// stacks them: `before` collapses at the box's top, and a code block keeps
/// its padding. `boxes` gives each box with its run of `blocks`, in block
/// order, and every block is in one. A block is shaped at its box's width,
/// and its piece holds all its rows.
/// The spare lines that end a box after a card take no room: each sits at
/// the card's bottom edge and the box ends there, so the box, its handles,
/// and its connections hug the card that is drawn.
pub fn place_canvas(blocks: Vec<Placed>, boxes: Vec<(Shown, Range<usize>)>) -> Frame {
    let mut pieces = Vec::with_capacity(blocks.len());
    let mut columns = Vec::with_capacity(boxes.len());
    for (column, (textbox, run)) in boxes.into_iter().enumerate() {
        let [x, top] = textbox.origin.map(px);
        let spare = spare_end(&blocks, run.clone());
        let mut y = top;
        for ix in run.clone() {
            let placed = &blocks[ix];
            let style = placed.style();
            let rows = placed.rows();
            if spare.contains(&ix) {
                pieces.push(Piece {
                    block: ix,
                    page: column,
                    rows: 0..rows,
                    origin: point(x, y),
                });
                continue;
            }
            y += if ix == run.start {
                px(0.)
            } else {
                style.before
            } + style.pad;
            pieces.push(Piece {
                block: ix,
                page: column,
                rows: 0..rows,
                origin: point(x, y),
            });
            y += placed.span(0..rows) + style.pad + style.below;
        }
        let held = &blocks[run.start..spare.start];
        let image = held.iter().any(|placed| {
            placed
                .layout()
                .is_some_and(|layout| layout.image().is_some())
        });
        let lone_card = held.len() == 1 && held[0].style().whole;
        let holds = if image {
            BoxHolds::Image
        } else if lone_card {
            BoxHolds::Card
        } else if held.len() == 1 && held[0].style().mono {
            BoxHolds::Code
        } else {
            BoxHolds::Text
        };
        // A box that holds text keeps its least height, under its text; a
        // flashcard, code, or an image alone is its own frame and keeps the
        // height it has.
        let text_height = y - top;
        let height = match (holds, textbox.min_height) {
            (BoxHolds::Text, Some(least)) => text_height.max(px(least)),
            _ => text_height,
        };
        columns.push(Column {
            id: textbox.id,
            seq: textbox.seq,
            border: textbox.border,
            fill: textbox.fill,
            text: textbox.text,
            frame: textbox.frame.painted(holds, false),
            holds,
            measured: blocks[run.clone()]
                .iter()
                .all(|placed| placed.layout().is_some()),
            image,
            lone_card,
            blocks: run,
            spare,
            bounds: Bounds::new(point(x, top), size(px(textbox.width), height)),
            text_height,
        });
    }
    Frame {
        blocks,
        pieces,
        index: OnceCell::new(),
        ground: Ground::Canvas(columns),
    }
}

/// The blocks at the end of `run` that take no room: the spare lines after
/// its last card, when everything after that card is spare. An empty range
/// at `run.end` when there are none. A box's first block always counts.
fn spare_end(blocks: &[Placed], run: Range<usize>) -> Range<usize> {
    let mut start = run.end;
    while start > run.start + 1 && blocks[start - 1].spare {
        start -= 1;
    }
    if start < run.end && blocks[start - 1].style().whole {
        start..run.end
    } else {
        run.end..run.end
    }
}

/// What a box's blocks are laid out in: its width, at its text's size and
/// alignment.
pub fn box_room(width: Pixels, text: BoxText) -> Room {
    Room {
        width,
        height: None,
        size: text.size,
        align: text.align,
        lead: Lead::None,
    }
}

/// The part a paragraph plays in its box on a note space: in a card box of
/// text in the text's own colour, not a shape's label, the first block is
/// the bold title and the rest the quieter body. `first` says whether the
/// block starts its box. A box of one card, code, or image has no
/// paragraph that shows, so it needs no test here.
pub fn box_lead(shown: &Shown, label: bool, pdf: bool, first: bool) -> Lead {
    let card = shown.frame == BoxFrame::Card && !label && !pdf;
    match (card && shown.text.color == Tint::Text, first) {
        (false, _) => Lead::None,
        (true, true) => Lead::Title,
        (true, false) => Lead::Body,
    }
}

/// The room block `block` of a note space's box is laid out in: its box's,
/// with the part it plays there.
pub fn block_room(document: &flumen_model::Document, block: &flumen_model::Block) -> Option<Room> {
    let id = block.textbox()?;
    let textbox = document.textbox(id)?;
    let room = box_room(px(textbox.width()), textbox.text());
    if document.layout() != flumen_model::Layout::Canvas || block.kind() != BlockKind::Paragraph {
        return Some(room);
    }
    let run = document.box_blocks(id)?;
    let first = document
        .get(run.start)
        .is_some_and(|b| b.id() == block.id());
    let label = flumen_model::label_shape(document, id).is_some();
    Some(room.with_lead(box_lead(&Shown::from(textbox), label, false, first)))
}

/// What a frame knows about a block's size.
#[derive(Clone)]
pub enum Metrics {
    Measured(Rc<BlockLayout>),
    /// Shaped before, but its text changed since. Placed with the old row
    /// count until it is shaped again.
    Stale {
        style: BlockStyle,
        rows: NonZeroUsize,
    },
    /// Never shaped. The row count is a guess.
    Estimated {
        style: BlockStyle,
        rows: NonZeroUsize,
    },
}

/// A block as one frame sees it.
pub struct Placed {
    pub id: BlockId,
    pub metrics: Metrics,
    pub marker: Marker,
    /// On a canvas, an empty paragraph that holds neither end of the
    /// selection and no ink, which `place_canvas` gives no room after a card
    /// that ends a box. On Pages, the first heading when it says the note's
    /// title, which the head shows instead (`Document::title_heading`). It
    /// takes no room, shows nothing, and takes no click or caret.
    pub spare: bool,
}

impl Placed {
    fn layout(&self) -> Option<&Rc<BlockLayout>> {
        match &self.metrics {
            Metrics::Measured(layout) => Some(layout),
            Metrics::Stale { .. } | Metrics::Estimated { .. } => None,
        }
    }

    fn style(&self) -> &BlockStyle {
        match &self.metrics {
            Metrics::Measured(layout) => &layout.style,
            Metrics::Stale { style, .. } | Metrics::Estimated { style, .. } => style,
        }
    }

    /// Real rows, or the guess a stale or estimated block is placed with.
    fn rows(&self) -> usize {
        match &self.metrics {
            Metrics::Measured(layout) => layout.rows().len(),
            Metrics::Stale { rows, .. } | Metrics::Estimated { rows, .. } => rows.get(),
        }
    }

    /// How tall `rows` stand together: a table's by its rows' bands, any
    /// other block's a line each.
    fn span(&self, rows: Range<usize>) -> Pixels {
        match &self.metrics {
            Metrics::Measured(layout) => layout.span(rows),
            _ => self.style().line_height * rows.len() as f32,
        }
    }

    /// How tall a table's header row is, when a sheet it runs onto shows
    /// the header again over its rows there. `None` for any other block,
    /// and for a table with no header or no row past it.
    fn repeated_header(&self) -> Option<Pixels> {
        let table = self.layout()?.table()?;
        (table.header && table.bands.len() > 1).then(|| table.bands[0].height)
    }

    /// What a page break never cuts, each with its height.
    fn units(&self) -> Vec<(Range<usize>, Pixels)> {
        match &self.metrics {
            Metrics::Measured(layout) => layout.units(),
            _ => {
                let height = self.style().line_height;
                (0..self.rows()).map(|row| (row..row + 1, height)).collect()
            }
        }
    }

    /// How far below the top of a piece that starts at `start` row `row`
    /// sits.
    fn row_offset(&self, start: usize, row: usize) -> Pixels {
        match &self.metrics {
            Metrics::Measured(layout) => layout.row_offset(start, row),
            _ => self.style().line_height * (row - start) as f32,
        }
    }
}

/// Rows of one block that sit together on one sheet. A block cut by a page
/// break has a piece on each sheet. On a canvas a block is one piece. The
/// rows of a stale or estimated block are its guess.
#[derive(Clone, PartialEq, Debug)]
struct Piece {
    block: usize,
    /// The sheet, or on a canvas the box by its index in `Ground::Canvas`.
    page: usize,
    rows: Range<usize>,
    /// The top-left of the first row's line box, at the block's left edge.
    origin: Point<Pixels>,
}

/// One placement of the whole document, in page units. On Pages, x = 0 is
/// the sheet's left edge and y = 0 the top of the desk above the first
/// sheet. On a canvas they are the canvas origin.
pub struct Frame {
    blocks: Vec<Placed>,
    /// In flow order, which on Pages is also top to bottom.
    pieces: Vec<Piece>,
    /// Each block's index by id, made the first time one is looked up, since
    /// a kept canvas frame answers many lookups.
    index: OnceCell<HashMap<BlockId, usize>>,
    ground: Ground,
}

/// What a frame's pieces sit on.
enum Ground {
    Sheets(Sheets),
    /// The boxes in block order.
    Canvas(Vec<Column>),
}

struct Sheets {
    paper: Paper,
    pages: usize,
    height: Pixels,
    /// The first block that was never measured, and the y where its space
    /// begins. A stale block doesn't count.
    frontier: Option<(usize, Pixels)>,
}

/// A text box as one frame places it.
#[derive(Clone, PartialEq, Debug)]
pub struct Column {
    pub id: BoxId,
    pub seq: u64,
    /// The colour of its border, when it has one.
    pub border: Option<Tint>,
    /// What paints under its text, when it has a background.
    pub fill: Option<BoxFill>,
    /// Its text's colour, size, and alignment.
    pub text: BoxText,
    /// The frame it paints: a card unless it is set plain, holds a card,
    /// code, or an image alone, or sits on a PDF.
    pub frame: BoxFrame,
    /// What it holds, as far as its frame goes.
    pub holds: BoxHolds,
    /// Its blocks, by index, which are also its pieces.
    pub blocks: Range<usize>,
    /// The spare lines that end it after a card, which take no room, show
    /// nothing, and take no click or ink. Empty, at `blocks.end`, when
    /// there are none. The caret still reaches them from the keyboard, and
    /// then they hold it and count again.
    pub spare: Range<usize>,
    /// The box's origin and width, and its height: its text's, or the
    /// least height it keeps when that is taller.
    pub bounds: Bounds<Pixels>,
    /// How tall its text alone is, which a drag of its least height can't
    /// go below.
    pub text_height: Pixels,
    /// Whether every block is measured and none is stale, so its height is
    /// final.
    pub measured: bool,
    /// Whether it holds an image, which fills it. An image is always
    /// measured, so this never changes as the box is shaped.
    pub image: bool,
    /// Whether it holds one card and nothing else, so the box is the card.
    pub lone_card: bool,
}

impl Column {
    /// Its painted frame, where its border and its pick outline go: its
    /// bounds with `box_pad` around them, a card's padding or a plain box's
    /// thin outline, or its bounds alone for an image, so its corner handle
    /// sits on the outline's corner, and for a lone card, which is the box.
    pub fn outline(&self) -> Bounds<Pixels> {
        let [x, y] = box_pad(self.frame, self.holds, false).map(px);
        let b = self.bounds;
        Bounds::new(
            point(b.left() - x, b.top() - y),
            size(b.size.width + x * 2., b.size.height + y * 2.),
        )
    }

    /// Whether it paints as a card.
    pub fn card(&self) -> bool {
        self.frame == BoxFrame::Card
    }

    /// The radius of its frame's corners on screen at `zoom`: a card's
    /// scale with the zoom, a plain box's thin outline keeps 3 px.
    pub fn radius(&self, zoom: f32) -> Pixels {
        match self.card() {
            true => CARD_RADIUS * zoom,
            false => px(3.),
        }
    }

    /// What a person sees and touches as the box: a card's frame, or a
    /// plain box's text, whose thin outline sits just outside it. Its
    /// handles, connection dots, and line controls sit around it, and a
    /// marquee or a frame holds the box when it holds this. The caret,
    /// find, and what is stored keep the text's bounds.
    pub fn touch(&self) -> Bounds<Pixels> {
        if self.card() {
            self.outline()
        } else {
            self.bounds
        }
    }
}

/// Where on a text box a point is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BoxPart {
    Handle(Handle),
    /// What picks it up and moves it: the margin around a text box's text,
    /// or the whole of an image box.
    Grip,
    Text,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handle {
    /// A text box's left or right edge, its corners included, which its
    /// rows wrap at. The left edge takes the box's origin with it.
    Edge { left: bool },
    /// One of an image box's corners. The image's height follows its
    /// width, and the opposite corner stays put.
    Corner { left: bool, top: bool },
    /// One of a text box's corners, which sets its width and the least
    /// height it keeps, and the opposite corner stays put.
    Size { left: bool, top: bool },
}

impl Handle {
    /// The widths the model keeps the box in, so a drag shows what the
    /// release commits.
    pub fn widths(self) -> RangeInclusive<f32> {
        TextBox::widths(matches!(self, Handle::Corner { .. }))
    }

    /// Whether the drag moves the box's left edge, so its origin.
    pub fn left(self) -> bool {
        match self {
            Handle::Edge { left } | Handle::Corner { left, .. } | Handle::Size { left, .. } => left,
        }
    }

    /// The same handle on a box that keeps no least height, as a text box
    /// on a PDF: a text box's corner takes its edge.
    pub fn widthwise(self) -> Handle {
        match self {
            Handle::Size { left, .. } => Handle::Edge { left },
            handle => handle,
        }
    }
}

/// A shape's four connection handles on screen, by side.
pub type ShapeHandles = [(BoxSide, Point<Pixels>); 4];

/// What the pointer shows over a canvas's boxes, by box id.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct CanvasMarks {
    /// The boxes that show their grip and their handle.
    pub handles: Vec<BoxId>,
    /// The picked boxes, each outlined.
    pub picked: Vec<BoxId>,
    /// The box around the whole selection, when it shows.
    pub group: Option<PageRect>,
    /// The rectangle being dragged out to pick boxes.
    pub marquee: Option<PageRect>,
    /// Where a pending click will start a box when you type.
    pub pending: Option<PagePoint>,
    /// The boxes that show the four handles a connection starts from.
    pub connectors: Vec<BoxId>,
    /// The connection handles shapes show, on screen, with the one a drop
    /// would land on lit.
    pub shape_handles: Vec<(ShapeHandles, Option<BoxSide>)>,
    /// The box a connection being made would land on, and by which side.
    pub target: Option<(BoxId, Option<BoxSide>)>,
    /// The boxes that show a faint outline, so a box with no fill can be
    /// found.
    pub outlined: Vec<BoxId>,
    /// The box under the pointer, which shows its remove button and its
    /// resize corner.
    pub hovered: Option<BoxId>,
    /// The box being written in, which shows a focus ring.
    pub editing: Option<BoxId>,
    /// The box whose remove button is under the pointer, lit as a button.
    pub remove_lit: Option<BoxId>,
}

/// A card's frame on one piece, in page units. `top` and `bottom` say
/// whether the piece holds the card's real top or bottom edge, rather than
/// a page break's cut.
struct CardPiece {
    frame: Bounds<Pixels>,
    top: bool,
    bottom: bool,
    /// Each part of the card whose first row is on this piece.
    parts: Vec<PartRow>,
    /// On a page, what the design dresses the editable form in.
    dress: Option<Dressed>,
}

/// A page card's editable form as the design shows it, on one piece, in
/// page units: the strip with its `×`, a labelled field round each part,
/// and the Done button under the answer.
#[derive(Clone, PartialEq, Debug)]
struct Dressed {
    /// The strip and its `×`, while the piece holds the card's top.
    strip: Option<(Bounds<Pixels>, Bounds<Pixels>)>,
    fields: Vec<Field>,
    /// While the piece holds the card's bottom.
    done: Option<Bounds<Pixels>>,
}

/// One of a dressed card's fields: its part, its box, and whether the part
/// is empty, which shows its placeholder.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Field {
    part: Part,
    bounds: Bounds<Pixels>,
    blank: bool,
}

/// How far a dressed card's fields sit in from its frame, on both sides.
const FIELD_INSET: Pixels = px(16.);
/// How far a field's label sits above the field, and its line's height.
const FIELD_LABEL_ABOVE: Pixels = px(19.);
const FIELD_LABEL_LINE: Pixels = px(15.);
/// The Done button: how far under the last field, and its size.
const DONE_GAP: Pixels = px(5.);
const DONE_SIZE: Size<Pixels> = Size {
    width: px(68.),
    height: px(27.),
};

impl CardPiece {
    /// The divider's y, on the top edge of the answer's first row.
    fn divider(&self) -> Option<Pixels> {
        self.parts
            .iter()
            .find(|row| row.part == Part::Answer)
            .map(|row| row.top)
    }

    fn shown(&self, part: Part) -> PartShown {
        match self.parts.iter().find(|row| row.part == part) {
            None => PartShown::Absent,
            Some(row) if row.blank => PartShown::Placeholder,
            Some(_) => PartShown::Letter,
        }
    }
}

/// The first row of one part of a card, with its top. It shows the part's
/// letter, and the part's name too while the part is empty. Both are
/// painted, never stored.
#[derive(Clone, Copy, PartialEq, Debug)]
struct PartRow {
    part: Part,
    top: Pixels,
    blank: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Part {
    Question,
    Answer,
}

impl Part {
    fn letter(self) -> &'static str {
        match self {
            Part::Question => trc("card letter", "Q"),
            Part::Answer => trc("card letter", "A"),
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Part::Question => tr("Question"),
            Part::Answer => tr("Answer"),
        }
    }

    /// What an empty field says, as the design's placeholders do.
    fn prompt(self) -> &'static str {
        match self {
            Part::Question => tr("Type a question"),
            Part::Answer => tr("Type an answer"),
        }
    }
}

/// A measured row on a sheet: its piece, its block's layout, its index in
/// that layout, and its line box from the text's left edge to the row's
/// end.
type SheetRow<'a> = (&'a Piece, &'a BlockLayout, usize, Bounds<Pixels>);

/// A caret position by block index, as the frame knows blocks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Spot {
    pub block: usize,
    pub offset: u32,
}

/// A point in page units. Only `ViewMap` makes one from a window point.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PagePoint(Point<Pixels>);

impl PagePoint {
    pub fn offset(self, by: [f32; 2]) -> PagePoint {
        PagePoint(point(self.0.x + px(by[0]), self.0.y + px(by[1])))
    }

    pub fn coords(self) -> [f32; 2] {
        [self.0.x, self.0.y].map(f32::from)
    }

    /// How far this point is from `origin`, as a stroke stores it.
    pub fn from(self, origin: PagePoint) -> [f32; 2] {
        [
            f32::from(self.0.x - origin.0.x),
            f32::from(self.0.y - origin.0.y),
        ]
    }

    pub fn new(x: f32, y: f32) -> PagePoint {
        PagePoint(point(px(x), px(y)))
    }
}

/// A rectangle in page units. Only `ViewMap` turns one into window pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PageRect(pub(super) Bounds<Pixels>);

impl PageRect {
    /// The smallest rectangle holding every point, or `None` for none.
    pub fn around(points: impl IntoIterator<Item = PagePoint>) -> Option<PageRect> {
        let mut points = points.into_iter();
        let first = points.next()?.0;
        let (mut min, mut max) = (first, first);
        for PagePoint(p) in points {
            min = point(min.x.min(p.x), min.y.min(p.y));
            max = point(max.x.max(p.x), max.y.max(p.y));
        }
        Some(PageRect(Bounds::from_corners(min, max)))
    }

    pub fn width(self) -> Pixels {
        self.0.size.width
    }

    pub fn height(self) -> Pixels {
        self.0.size.height
    }

    pub fn origin(self) -> PagePoint {
        PagePoint(self.0.origin)
    }

    /// Whether `other` is wholly inside this rectangle.
    pub fn holds(self, other: Bounds<Pixels>) -> bool {
        self.0.left() <= other.left()
            && self.0.top() <= other.top()
            && self.0.right() >= other.right()
            && self.0.bottom() >= other.bottom()
    }

    /// Whether `other` is wholly inside this rectangle.
    pub fn encloses(self, other: PageRect) -> bool {
        self.holds(other.0)
    }

    /// This rectangle with `by` more on every side.
    pub fn grow(self, by: f32) -> PageRect {
        PageRect(self.0.dilate(px(by)))
    }

    pub fn contains(self, at: PagePoint) -> bool {
        self.0.contains(&at.0)
    }

    /// A box in page units, such as a text box's bounds.
    /// The rectangle as GPUI bounds, in page units.
    pub fn bounds(self) -> Bounds<Pixels> {
        self.0
    }

    pub fn of(bounds: Bounds<Pixels>) -> PageRect {
        PageRect(bounds)
    }

    /// Edges `[left, top, right, bottom]` measured from `origin`, as a
    /// stroke keeps its bounds.
    pub fn from_edges(origin: PagePoint, [l, t, r, b]: [f32; 4]) -> PageRect {
        let at = |x: f32, y: f32| origin.offset([x, y]).0;
        PageRect(Bounds::from_corners(at(l, t), at(r, b)))
    }

    pub fn union(self, other: PageRect) -> PageRect {
        PageRect(self.0.union(&other.0))
    }

    /// This rectangle moved by `by` page units.
    pub fn offset(self, by: [f32; 2]) -> PageRect {
        PageRect(Bounds::new(self.origin().offset(by).0, self.0.size))
    }

    /// Whether the two share any point, edges included.
    pub fn meets(self, other: PageRect) -> bool {
        self.0.left() <= other.0.right()
            && other.0.left() <= self.0.right()
            && self.0.top() <= other.0.bottom()
            && other.0.top() <= self.0.bottom()
    }
}

/// Where a stroke may start, and what the stroke being drawn belongs to: a
/// sheet on Pages, or anywhere on a canvas.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Drawable {
    Sheet(usize),
    Canvas,
}

/// What a stroke's ink sits on in one frame: a sheet, which clips it; the
/// text of a box, by its index in `Frame::boxes`, which it paints with; or
/// the bare canvas.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InkOn {
    Sheet(usize),
    Box(usize),
    Canvas,
}

impl From<Drawable> for InkOn {
    fn from(on: Drawable) -> InkOn {
        match on {
            Drawable::Sheet(page) => InkOn::Sheet(page),
            Drawable::Canvas => InkOn::Canvas,
        }
    }
}

/// What a view shows the ink of.
#[derive(Clone, PartialEq, Debug)]
pub enum InkInView {
    /// The sheets in view: a stroke shows when its anchor resolves on one.
    Sheets(Range<usize>),
    /// The part of a canvas in view: a stroke shows when its bounds meet
    /// it, wherever its anchor is.
    Bounds(PageRect),
}

/// What a stroke attaches to, by block index.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum InkSpot {
    /// Follows the character at the spot.
    Text(Spot),
    /// Follows the row that holds the spot, beside the text area.
    Margin(Spot),
    /// Stays at a place on a canvas.
    Canvas(PagePoint),
}

/// Where an anchor resolves in one frame: what its ink sits on and the
/// origin its points are measured from.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct InkOrigin {
    pub on: InkOn,
    pub at: PagePoint,
}

/// The scroll position. `Row` puts the viewport top `dy` below the line-box
/// top of the block's visual row `row`, so it means the same thing in any
/// piece of a block, and estimates replaced above it never move it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ScrollAnchor {
    /// The top of the frame, where a document opens.
    Start,
    Row {
        block: BlockId,
        row: usize,
        dy: Pixels,
    },
}

/// Where PageUp or PageDown puts the caret.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Landing {
    At(Spot, Affinity),
    /// The target is above the first row.
    Start,
    /// The target is below the last row.
    End,
    /// The row nearest the target belongs to a block that isn't measured.
    /// Shape it, place again, and ask again.
    Measure(usize),
}

/// The page the page indicator shows. The count is known once every block
/// is measured.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PageNumber {
    /// From 0.
    pub page: usize,
    of: Option<usize>,
}

impl fmt::Display for PageNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.of {
            Some(pages) => f.write_str(&trf!(
                "Page {page} of {count}",
                page = self.page + 1,
                count = pages
            )),
            None => f.write_str(&trf!("Page {page}", page = self.page + 1)),
        }
    }
}

/// A stroke resolved for one frame: what it sits on, its anchor's origin,
/// and its path at zoom 1 in page units from that origin. Painted in the
/// order given: over a sheet's text and clipped to the sheet, over a box's
/// text and under newer boxes, or on the bare canvas among the boxes by
/// `seq`.
pub struct PlacedInk {
    /// Where it paints among the note's boxes and drawings.
    pub seq: u64,
    pub on: InkOn,
    pub origin: PagePoint,
    pub mark: InkMark,
    pub color: Hsla,
    /// What paints it instead of `color`: a shape's gradient fill.
    pub gradient: Option<Background>,
}

/// What paints a stroke: its path, at zoom 1 in page units from its
/// anchor's origin, or on a far-out canvas a dot over what it covers.
#[derive(Clone)]
pub enum InkMark {
    Path(Rc<Path<Pixels>>),
    Dot(PageRect),
}

impl InkMark {
    /// The same mark for a stroke moved by `by` page units.
    pub fn offset(&self, by: [f32; 2]) -> InkMark {
        match self {
            InkMark::Path(path) => InkMark::Path(path.clone()),
            InkMark::Dot(rect) => InkMark::Dot(rect.offset(by)),
        }
    }
}

/// A stroke's mark in window pixels, ready to paint.
enum Mark {
    Path(Path<Pixels>),
    Dot(Bounds<Pixels>),
}

/// Adds the time since its start to a total when dropped, however the
/// scope it guards ends.
struct TookInto<'a>(&'a std::cell::Cell<Duration>, Instant);

impl Drop for TookInto<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() + self.1.elapsed());
    }
}

/// What one layer of ink paints, in stroke order: one path for each run of
/// strokes of one colour, and a dot as a round quad as wide as what its
/// stroke covers, and at least a pixel. GPUI paints the quads of one draw
/// order before its paths, and every run of paths costs it a pass over the
/// whole window, so a layer that holds both paths and dots paints its dots
/// as squares in the paths instead, keeping stroke order in one pass.
fn layer_marks(view: &ViewMap, layer: &[&PlacedInk]) -> Vec<(Mark, Background)> {
    let has = |dot: bool| {
        layer
            .iter()
            .any(|ink| matches!(ink.mark, InkMark::Dot(_)) == dot)
    };
    let mixed = has(true) && has(false);
    let mut marks: Vec<(Mark, Background)> = vec![];
    // A gradient spans its own path's bounds, so it never joins a run.
    let mut joins = true;
    for ink in layer {
        let square = match &ink.mark {
            InkMark::Path(path) => {
                let paint = ink.gradient.unwrap_or_else(|| ink.color.into());
                match marks.last_mut() {
                    Some((Mark::Path(run), color))
                        if joins && ink.gradient.is_none() && *color == paint =>
                    {
                        view.extend_path(run, ink.origin.0, path);
                    }
                    _ => marks.push((Mark::Path(view.path(ink.origin.0, path)), paint)),
                }
                joins = ink.gradient.is_none();
                continue;
            }
            InkMark::Dot(rect) => {
                let rect = view.rect(rect.0);
                let across = rect.size.width.max(rect.size.height).max(px(1.));
                Bounds::new(
                    rect.center() - point(across, across) / 2.,
                    size(across, across),
                )
            }
        };
        joins = true;
        let paint: Background = ink.color.into();
        if !mixed {
            marks.push((Mark::Dot(square), paint));
            continue;
        }
        match marks.last_mut() {
            Some((Mark::Path(run), color)) if *color == paint => push_square(run, square),
            _ => {
                let mut run = Path::new(square.origin);
                push_square(&mut run, square);
                marks.push((Mark::Path(run), paint));
            }
        }
    }
    marks
}

/// Adds `square` to `path` as two triangles.
fn push_square(path: &mut Path<Pixels>, square: Bounds<Pixels>) {
    let (a, b) = (square.origin, square.top_right());
    let (c, d) = (square.bottom_right(), square.bottom_left());
    let inside = (point(0., 1.), point(0., 1.), point(0., 1.));
    path.push_triangle((a, b, c), inside);
    path.push_triangle((a, c, d), inside);
}

/// How a frame paints text: as glyphs, or on a canvas below 40% as one
/// rounded bar per row, as wide as the row's text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Text {
    Glyphs,
    Bars,
}

impl Text {
    pub fn on_canvas(view: &ViewMap) -> Text {
        match view.zoom < BARS_BELOW {
            true => Text::Bars,
            false => Text::Glyphs,
        }
    }
}

/// The side of a line's control on screen, and its gap from the text's
/// right edge, which clears a text box's width handle.
const CONTROL_SIDE: Pixels = px(20.);
const CONTROL_GAP: Pixels = px(8.);
/// How far a tinted run of blocks reaches past its text column on each
/// side, in page units.
const TINT_PAD: Pixels = px(6.);

/// Which lines carry a control: a checklist line its task button, and in
/// the Inbox every line, as part of a capture.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Lines {
    Checks,
    All,
}

/// A measured line in view that can carry a control, by block index.
#[derive(Clone, PartialEq, Debug)]
pub struct ControlLine {
    pub block: usize,
    /// Where the pointer is on the line: its rows on each piece, across the
    /// sheet on Pages, and across its box and the slot on a canvas.
    pub bands: Vec<PageRect>,
    /// Where a control sits, at the right end of the line's last row, when
    /// that row is placed.
    pub slot: Option<PageRect>,
}

impl ControlLine {
    /// The slot right of `slot`, the same gap on, for a line with two
    /// controls.
    pub fn next_slot(slot: PageRect, view: &ViewMap) -> PageRect {
        let step = view.page_length(CONTROL_GAP + CONTROL_SIDE);
        PageRect(Bounds::new(
            point(slot.0.origin.x + step, slot.0.origin.y),
            slot.0.size,
        ))
    }
}

/// A code block's background on one piece in view, by block index.
#[derive(Clone, PartialEq, Debug)]
pub struct CodePanel {
    pub block: usize,
    pub bounds: PageRect,
    /// The piece holds the block's first row, so the panel's top is the
    /// block's own.
    pub first: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ImagePiece {
    pub block: usize,
    /// The sheet, or on a canvas the box by its index in `boxes`.
    pub on: usize,
    /// Where it shows, in page units.
    pub bounds: Bounds<Pixels>,
    /// Its top-left from its sheet's top-left corner, as `--report-pages`
    /// prints it, or in canvas units.
    pub at: [f32; 2],
    pub hash: ImageHash,
}

/// A block's text with the highlight or the strikethrough mark, as byte
/// ranges, which paint at paint time and never reshape.
#[derive(Clone, Default, Debug)]
pub struct Styled {
    pub highlight: Vec<Range<u32>>,
    pub strike: Vec<Range<u32>>,
}

impl Styled {
    /// The ranges `marks` gives either mark, or `None` when it gives
    /// neither.
    pub fn of(marks: &flumen_model::Marks) -> Option<Styled> {
        let mut styled = Styled::default();
        for (range, set) in marks.runs() {
            for (mark, out) in [
                (flumen_model::Mark::Highlight, &mut styled.highlight),
                (flumen_model::Mark::Strike, &mut styled.strike),
            ] {
                if !set.contains(mark) {
                    continue;
                }
                match out.last_mut() {
                    Some(last) if last.end == range.start => last.end = range.end,
                    _ => out.push(range.clone()),
                }
            }
        }
        (!styled.highlight.is_empty() || !styled.strike.is_empty()).then_some(styled)
    }
}

/// What a note card or a link card shows besides its own text, which the
/// editor reads from the library for each paint: nothing of it is the
/// note space's own text, so search and find never meet it.
#[derive(Clone)]
pub struct CardPaint {
    /// A note card's title, on its first row; empty for a link card, whose
    /// title is its text.
    pub title: SharedString,
    /// The muted line under the title: a link card's address, the kind of
    /// note a note card shows, or where that note went.
    pub below: Option<SharedString>,
    pub look: CardLook,
    /// The first blocks of the page a note card shows, laid out at the
    /// card's width, which paint under the title and fade at its foot.
    pub preview: Option<Rc<Frame>>,
}

/// How a note card's title paints, by its note: in the text's colour,
/// muted for a note in the Trash or one it can't show, or muted and struck
/// through for a note deleted for good.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CardLook {
    Live,
    Muted,
    Gone,
}

/// How tall the fade is at the foot of a note card's preview.
pub const CARD_FADE: Pixels = px(28.);
/// The size of the muted line under a card's title.
pub const CARD_BELOW_SIZE: Pixels = px(12.5);

/// `text` shaped in the interface's font at `size` and `weight`, cut with
/// an ellipsis to fit `width`.
pub(super) fn fitted_line(
    text: &SharedString,
    size: Pixels,
    weight: gpui::FontWeight,
    width: Pixels,
    window: &Window,
) -> ShapedLine {
    let shape = |text: SharedString| {
        let run = TextRun {
            len: text.len(),
            font: gpui::Font {
                weight,
                ..font(UI_FONT)
            },
            color: black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window.text_system().shape_line(text, size, &[run], None)
    };
    let whole = shape(text.clone());
    if whole.width <= width || text.is_empty() {
        return whole;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut keep = ((chars.len() as f32) * f32::from(width) / f32::from(whole.width)) as usize;
    loop {
        let cut: String = chars[..keep.min(chars.len())].iter().collect();
        let line = shape(format!("{}\u{2026}", cut.trim_end()).into());
        if line.width <= width || keep == 0 {
            return line;
        }
        keep -= 1;
    }
}

/// What the frame paints on top of the text.
#[derive(Default)]
pub struct Overlay {
    pub caret: Option<(Spot, Affinity)>,
    /// Vim's Normal and Visual show the caret as a block of one width.
    pub block_caret: bool,
    pub selection: Option<(Spot, Spot)>,
    /// The find bar's matches, by block index, and the current one, which
    /// paints stronger.
    pub found: Vec<(Spot, Spot)>,
    pub found_current: Option<(Spot, Spot)>,
    /// The IME composition, inside one block.
    pub composition: Option<(usize, Range<u32>)>,
    /// Blocks tinted whole behind their text, so they show as one thing:
    /// the capture whose menu is open.
    pub tint: Option<Range<usize>>,
    /// Grips, handles, outlines, and the marquee, on a canvas.
    pub marks: CanvasMarks,
    /// Each code block's syntax spans, by block index, coloured at paint
    /// time.
    pub code: HashMap<usize, Rc<[Span]>>,
    /// What each image in view paints, by block index. A piece missing
    /// here paints its placeholder.
    pub images: HashMap<usize, ImagePaint>,
    /// What each image on a card's face in view paints.
    pub face_images: HashMap<ImageHash, ImagePaint>,
    /// Each card that has a colour, by block index, which its edge shows.
    pub card_colors: HashMap<usize, TagColor>,
    /// Each block's links as byte ranges with their look, by block index,
    /// which paint in the link colour and underlined, or muted, or struck
    /// through.
    pub links: HashMap<usize, Vec<(Range<u32>, super::link::LinkLook)>>,
    /// The quote lines, by block index, which paint a bar down their left.
    pub quotes: std::collections::HashSet<usize>,
    /// The dividers, by block index, which paint a line across.
    pub dividers: std::collections::HashSet<usize>,
    /// The callouts, by block index, which paint a tinted band with an
    /// icon before the title.
    pub callouts: HashMap<usize, flumen_model::Callout>,
    /// The callout the caret is in, by block index, which shows a faint
    /// Title on its empty title and Write here on its empty body. Painted,
    /// never stored, so no export or tool sees them.
    pub writing: Option<usize>,
    /// The checklist line under the pointer, by block index, which takes
    /// the hover fill behind it.
    pub hover_line: Option<usize>,
    /// Each block's highlighted and struck-through text, by block index.
    pub styled: HashMap<usize, Styled>,
    /// The cards suspended from Study, by block index, which their faces
    /// say.
    pub suspended: std::collections::HashSet<usize>,
    /// The dot grid's spacing in page units, while it shows.
    pub grid: Option<f32>,
    /// The connections in view, oldest first.
    pub lines: Vec<LinePaint>,
    /// The frames on a note space, which paint under everything, oldest
    /// first.
    pub frames: Vec<FramePaint>,
    /// The line of a connection being made.
    pub preview: Option<Rc<Drawn>>,
    /// The card being flipped, by block index, and how far the flip has
    /// gone, from 0 to 1.
    pub flip: Option<(usize, f32)>,
    /// Checklist boxes currently playing their brief 150 ms completion pop,
    /// by block index (`0.0..1.0`). Empty when idle.
    pub check_pops: HashMap<usize, f32>,
    /// Paint no ground under a canvas, as over a PDF's pages.
    pub bare: bool,
    /// What each note card and link card shows, by box index.
    pub cards: HashMap<usize, CardPaint>,
}

/// A card's placed geometry for visual export, in page units.
pub(super) struct CardExport {
    pub frame: Bounds<Pixels>,
    pub divider: Option<Pixels>,
    pub parts: Vec<CardExportPart>,
}

/// One part (Question or Answer) of an exported card.
pub(super) struct CardExportPart {
    pub letter: &'static str,
    pub placeholder: &'static str,
    pub top: Pixels,
    pub row: usize,
    pub blank: bool,
}

impl Frame {
    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    pub fn id(&self, block: usize) -> BlockId {
        self.blocks[block].id
    }

    pub fn index_of(&self, id: BlockId) -> Option<usize> {
        let index = self.index.get_or_init(|| {
            self.blocks
                .iter()
                .enumerate()
                .map(|(ix, placed)| (placed.id, ix))
                .collect()
        });
        index.get(&id).copied()
    }

    pub fn layout(&self, block: usize) -> Option<&Rc<BlockLayout>> {
        self.blocks.get(block)?.layout()
    }

    pub(super) fn block_marker(&self, block: usize) -> Marker {
        self.blocks
            .get(block)
            .map_or(Marker::None, |placed| placed.marker)
    }

    /// A table's grid on a canvas, where a block is one piece.
    pub(super) fn block_table_grid(&self, block: usize) -> Option<TableGrid> {
        let piece = self.pieces_of(block).next()?;
        self.table_grid(piece)
    }

    pub(super) fn piece_origin(&self, block: usize) -> Option<Point<Pixels>> {
        self.pieces_of(block).next().map(|piece| piece.origin)
    }

    pub(super) fn block_panel(&self, block: usize) -> Option<Bounds<Pixels>> {
        let piece = self.pieces_of(block).next()?;
        self.panel(piece).map(|(bounds, _, _)| bounds)
    }

    pub(super) fn block_checkbox(&self, block: usize) -> Option<Bounds<Pixels>> {
        self.checkbox(block)
    }

    pub(super) fn block_card(&self, block: usize) -> Option<CardExport> {
        let piece = self.pieces_of(block).next()?;
        let layout = self.blocks[block].layout()?;
        let card = layout.card?;
        let (frame, _, _) = self.panel(piece)?;
        let mut parts = vec![CardExportPart {
            letter: Part::Question.letter(),
            placeholder: Part::Question.placeholder(),
            top: piece.origin.y,
            row: 0,
            blank: card.blank_question,
        }];
        let mut divider = None;
        if let Some(answer) = card.answer {
            let top = piece.origin.y + layout.line_height() * answer.first as f32;
            divider = Some(top);
            parts.push(CardExportPart {
                letter: Part::Answer.letter(),
                placeholder: Part::Answer.placeholder(),
                top,
                row: answer.first,
                blank: answer.blank,
            });
        }
        Some(CardExport {
            frame,
            divider,
            parts,
        })
    }

    fn sheets(&self) -> Option<&Sheets> {
        match &self.ground {
            Ground::Sheets(sheets) => Some(sheets),
            Ground::Canvas(_) => None,
        }
    }

    /// The boxes in block order. None on Pages.
    pub fn boxes(&self) -> &[Column] {
        match &self.ground {
            Ground::Sheets(_) => &[],
            Ground::Canvas(columns) => columns,
        }
    }

    /// Pages only, so 0 on a canvas.
    pub fn height(&self) -> Pixels {
        self.sheets().map_or(px(0.), |sheets| sheets.height)
    }

    /// Pages only, so 0 on a canvas.
    pub fn pages(&self) -> usize {
        self.sheets().map_or(0, |sheets| sheets.pages)
    }

    pub fn frontier(&self) -> Option<usize> {
        self.sheets()?.frontier.map(|(block, _)| block)
    }

    /// Whether every block is measured and none is stale, so every break
    /// and the page count are final.
    pub fn measured(&self) -> bool {
        self.blocks.iter().all(|placed| placed.layout().is_some())
    }

    /// Where the note's name floats on the first sheet: the top left of a
    /// row `HEAD_ROW` tall above the text, `HEAD_GAP` over its first line,
    /// and the text's width. `None` on a canvas.
    /// Where a page with nothing written starts, and its line's style: its
    /// one shown block is an empty paragraph. `None` otherwise.
    fn empty_start(&self) -> Option<(Point<Pixels>, BlockStyle)> {
        let mut shown = self.pieces.iter().filter(|piece| !self.spare(piece));
        let piece = shown.next()?;
        if shown.next().is_some() {
            return None;
        }
        let layout = self.blocks[piece.block].layout()?;
        let style = layout.style;
        let plain = style.inset == px(0.)
            && style.pad == px(0.)
            && !style.mono
            && style.font_size <= px(17.)
            && layout.card.is_none()
            && layout.face.is_none();
        let empty = layout.rows().len() == 1 && layout.rows()[0].bytes.is_empty();
        (plain && empty).then_some((piece.origin, style))
    }

    /// The top left of the first sheet's first row, for the report. `None`
    /// on a canvas and in an empty frame.
    pub fn first_line(&self) -> Option<PagePoint> {
        self.sheets()?;
        self.pieces.first().map(|piece| PagePoint(piece.origin))
    }

    pub fn head(&self) -> Option<(PagePoint, Pixels)> {
        let paper = self.sheets()?.paper;
        if paper.flow {
            return Some((
                PagePoint(point(paper.margin, paper.desk + paper.top)),
                paper.text_width(),
            ));
        }
        let y = paper.content_top(0) - paper.tags - HEAD_GAP - HEAD_ROW;
        Some((PagePoint(point(paper.margin, y)), paper.text_width()))
    }

    /// The page under the view's centre line. A centre in a gap counts as
    /// the page below it. `None` on a canvas.
    pub fn page_number(&self, view: &ViewMap) -> Option<PageNumber> {
        let sheets = self.sheets()?;
        let centre = view.top + view.height() / 2.;
        Some(PageNumber {
            page: sheets.paper.page_or_next(centre, sheets.pages),
            of: self.measured().then_some(sheets.pages),
        })
    }

    /// Where each page's text starts: the block and the byte offset of the
    /// page's first row. `None` until every block is measured, and on a
    /// canvas.
    pub fn page_starts(&self) -> Option<Vec<Spot>> {
        if self.sheets().is_none() || !self.measured() {
            return None;
        }
        let mut starts: Vec<Spot> = vec![];
        for piece in &self.pieces {
            if starts.len() > piece.page {
                continue;
            }
            let layout = self.blocks[piece.block].layout()?;
            starts.push(Spot {
                block: piece.block,
                offset: layout.rows()[piece.rows.start].bytes.start,
            });
        }
        Some(starts)
    }

    /// The page a caret is drawn on, from 0. `None` on a canvas.
    pub fn page_of(&self, at: Spot, affinity: Affinity) -> Option<usize> {
        self.sheets()?;
        let row = self
            .blocks
            .get(at.block)?
            .layout()?
            .row_of(at.offset, affinity);
        self.pieces_of(at.block)
            .find(|piece| piece.rows.contains(&row))
            .map(|piece| piece.page)
    }

    /// Whether a block's place is final: on Pages, it sits above the
    /// frontier, and on a canvas, every block of its box is measured.
    fn settled_block(&self, block: usize) -> bool {
        match &self.ground {
            Ground::Sheets(sheets) => sheets.frontier.is_none_or(|(frontier, _)| block < frontier),
            Ground::Canvas(columns) => self
                .pieces
                .get(block)
                .is_some_and(|piece| columns[piece.page].measured),
        }
    }

    /// The y above which every break is final. Pages only, so 0 on a
    /// canvas.
    pub fn settled(&self) -> Pixels {
        self.sheets().map_or(px(0.), |sheets| {
            sheets.frontier.map_or(sheets.height, |(_, y)| y)
        })
    }

    /// The boxes any part of `view` shows, tested one by one, in paint
    /// order: a newer box over an older one. None on Pages.
    pub fn boxes_in(&self, view: &ViewMap) -> Vec<usize> {
        self.boxes_reaching(view, px(0.))
    }

    /// `boxes_in`, counting each box `reach` wider on its right, where its
    /// lines' controls sit.
    fn boxes_reaching(&self, view: &ViewMap, reach: Pixels) -> Vec<usize> {
        let shown = view.page_bounds();
        let mut boxes: Vec<usize> = (0..self.boxes().len())
            .filter(|&ix| {
                let b = self.boxes()[ix].outline();
                Bounds::new(b.origin, size(b.size.width + reach, b.size.height)).intersects(&shown)
            })
            .collect();
        boxes.sort_by_key(|&ix| self.boxes()[ix].seq);
        boxes
    }

    /// The blocks of the boxes `view` shows that are stale or estimated.
    pub fn unshaped_in(&self, view: &ViewMap) -> Vec<usize> {
        self.boxes_in(view)
            .into_iter()
            .flat_map(|ix| self.boxes()[ix].blocks.clone())
            .filter(|&block| self.blocks[block].layout().is_none())
            .collect()
    }

    /// The topmost box under `at`, by its index in `boxes`.
    pub fn box_at(&self, at: PagePoint) -> Option<usize> {
        let boxes = self.boxes();
        (0..boxes.len())
            .filter(|&ix| boxes[ix].touch().contains(&at.0))
            .max_by_key(|&ix| boxes[ix].seq)
    }

    /// The part of the topmost box a point is on, by the box's index in
    /// `boxes`: a handle, the grip, or the text, in that order of preference
    /// within one box. A text box's handles are its left and right edges,
    /// and its grip the margin around its text. An image box has a handle
    /// on each corner and is grip everywhere else, never text, so no caret
    /// goes into it. The handles reach a fixed distance on screen, whatever
    /// the zoom. Only a held box takes a press on its handles, which
    /// `under` in `pointer.rs` decides.
    /// Where box `ix`'s resize handles take a press, as `part_at` finds
    /// them, in window pixels: an image's corners, or a text box's two
    /// edges and, when its height follows the drag, its corners.
    pub fn handle_rects(&self, ix: usize, view: &ViewMap) -> Vec<Bounds<Pixels>> {
        let Some(column) = self.boxes().get(ix) else {
            return vec![];
        };
        let square = |x: Pixels, y: Pixels, half: Pixels| {
            Bounds::new(point(x - half, y - half), size(half * 2., half * 2.))
        };
        let corners = |b: Bounds<Pixels>, half: Pixels| {
            [
                (b.left(), b.top()),
                (b.right(), b.top()),
                (b.left(), b.bottom()),
                (b.right(), b.bottom()),
            ]
            .map(|(x, y)| square(x, y, half))
        };
        if column.image {
            let b = view.rect(column.bounds);
            return corners(b, IMAGE_HANDLE_REACH / 2.).to_vec();
        }
        let o = view.rect(column.outline());
        let half = IMAGE_HANDLE_REACH / 2.;
        let edge = |x: Pixels| {
            Bounds::new(
                point(x - HANDLE_REACH, o.top() + half),
                size(HANDLE_REACH * 2., (o.size.height - half * 2.).max(px(1.))),
            )
        };
        let mut rects = vec![edge(o.left()), edge(o.right())];
        if column.holds == BoxHolds::Text {
            rects.extend(corners(o, half));
        }
        rects
    }

    pub fn part_at(&self, at: PagePoint, view: &ViewMap) -> Option<(usize, BoxPart)> {
        let boxes = self.boxes();
        let reach = view.page_length(HANDLE_REACH);
        // An edge reaches only a little into the text, so a click at the
        // start or end of a row still places the caret, and never as far
        // out as the connection handles, whatever the zoom.
        let inside = view.page_length(HANDLE_INSIDE);
        let outmost = view.page_length(CONNECTOR_OTHER - CONNECTOR_REACH);
        let corner_reach = view.page_length(IMAGE_HANDLE_REACH / 2.);
        let at = at.0;
        let near = |outer: Pixels, edge: Pixels, x: Pixels, left: bool| match left {
            true => ((outer - reach).max(edge - outmost)..=edge + inside).contains(&x),
            false => (edge - inside..=(outer + reach).min(edge + outmost)).contains(&x),
        };
        let corner = |b: Bounds<Pixels>| {
            [false, true].into_iter().find_map(|left| {
                let x = if left { b.left() } else { b.right() };
                if (at.x - x).abs() > corner_reach {
                    return None;
                }
                [false, true].into_iter().find_map(|top| {
                    let y = if top { b.top() } else { b.bottom() };
                    ((at.y - y).abs() <= corner_reach).then_some(Handle::Corner { left, top })
                })
            })
        };
        let mut order: Vec<usize> = (0..boxes.len()).collect();
        order.sort_by_key(|&ix| std::cmp::Reverse(boxes[ix].seq));
        order.into_iter().find_map(|ix| {
            let b = boxes[ix].bounds;
            // A text box's edges are taken at its outline, where its handles
            // paint, and reach a little inside what it shows: into a plain
            // box's text, or into a card's frame.
            let o = boxes[ix].outline();
            let t = boxes[ix].touch();
            let rows = o.top() - reach..=o.bottom() + reach;
            // A text box's corners, where its handles paint, size it both
            // ways; a flashcard, code, or an image alone keeps its height.
            let sized = boxes[ix].holds == BoxHolds::Text;
            let part = if boxes[ix].image {
                if let Some(handle) = corner(b) {
                    BoxPart::Handle(handle)
                } else if b.contains(&at) {
                    BoxPart::Grip
                } else {
                    return None;
                }
            } else if let Some(Handle::Corner { left, top }) = corner(o).filter(|_| sized) {
                BoxPart::Handle(Handle::Size { left, top })
            } else if near(o.right(), t.right(), at.x, false) && rows.contains(&at.y) {
                BoxPart::Handle(Handle::Edge { left: false })
            } else if near(o.left(), t.left(), at.x, true) && rows.contains(&at.y) {
                BoxPart::Handle(Handle::Edge { left: true })
            } else if b.contains(&at) {
                BoxPart::Text
            } else if boxes[ix].outline().contains(&at) {
                BoxPart::Grip
            } else {
                return None;
            };
            Some((ix, part))
        })
    }

    /// The connection handle of one of `boxes` under `at`.
    pub fn connector_at(
        &self,
        at: PagePoint,
        view: &ViewMap,
        boxes: &[BoxId],
    ) -> Option<(BoxId, BoxSide)> {
        let at = view.point(at.0);
        self.boxes()
            .iter()
            .filter(|column| boxes.contains(&column.id))
            .find_map(|column| {
                let side = connectors(view.rect(column.touch()))
                    .into_iter()
                    .find(|(_, spot)| {
                        (spot.x - at.x).abs() <= CONNECTOR_REACH
                            && (spot.y - at.y).abs() <= CONNECTOR_REACH
                    })?
                    .0;
                Some((column.id, side))
            })
    }

    /// Whether `at` is in reach of box `id`'s connection handles: inside the
    /// box grown on each side past its handle there and `CONNECTOR_REACH`
    /// more, in screen pixels. A box whose handles show stays hovered
    /// there, so the pointer can cross the gap out to a handle. The side
    /// nearest the pointer when it is.
    pub fn connector_reach(&self, at: PagePoint, view: &ViewMap, id: BoxId) -> Option<BoxSide> {
        let column = self.boxes().iter().find(|column| column.id == id)?;
        let rect = view.rect(column.touch());
        let zone = Bounds::from_corners(
            point(
                rect.left() - CONNECTOR_OTHER - CONNECTOR_REACH,
                rect.top() - CONNECTOR_TOP - CONNECTOR_REACH,
            ),
            point(
                rect.right() + CONNECTOR_RIGHT + CONNECTOR_REACH,
                rect.bottom() + CONNECTOR_OTHER + CONNECTOR_REACH,
            ),
        );
        let on_screen = view.point(at.0);
        let inside = (zone.left()..=zone.right()).contains(&on_screen.x)
            && (zone.top()..=zone.bottom()).contains(&on_screen.y);
        inside.then(|| {
            super::connect::nearest_side(super::connect::edges(column.touch()), at.coords())
        })
    }

    /// Where box `ix`'s four connection handles are drawn in `view`, in
    /// canvas units, for `--report-canvas`.
    pub fn connector_spots(&self, ix: usize, view: &ViewMap) -> [(BoxSide, PagePoint); 4] {
        connectors(view.rect(self.boxes()[ix].touch()))
            .map(|(side, spot)| (side, view.to_page(spot)))
    }

    /// The frame of card `block`'s first piece, where its Cloze button sits
    /// while it is written in.
    pub fn card_panel(&self, block: usize) -> Option<PageRect> {
        let piece = self.pieces.iter().find(|piece| piece.block == block)?;
        self.blocks[block].layout()?.card.as_ref()?;
        let (bounds, first, _) = self.panel(piece)?;
        first.then_some(PageRect(bounds))
    }

    /// The frame of each card in box `ix`, as the painter draws it: a face,
    /// or its editable form while it is written in, for `--report-canvas`.
    pub fn card_frames(&self, ix: usize) -> Vec<Bounds<Pixels>> {
        self.pieces[self.boxes()[ix].blocks.clone()]
            .iter()
            .filter(|piece| self.blocks[piece.block].style().whole)
            .filter_map(|piece| Some(self.panel(piece)?.0))
            .collect()
    }

    /// The topmost box a connection dragged to `at` lands on, and the side
    /// nearest the pointer. Its handles count as part of it.
    pub fn drop_target(
        &self,
        at: PagePoint,
        view: &ViewMap,
        from: Option<BoxId>,
    ) -> Option<(BoxId, BoxSide)> {
        let others: Vec<BoxId> = self
            .boxes()
            .iter()
            .map(|column| column.id)
            .filter(|id| Some(*id) != from)
            .collect();
        if let Some(on_handle) = self.connector_at(at, view, &others) {
            return Some(on_handle);
        }
        let ix = self.box_at(at)?;
        let column = &self.boxes()[ix];
        let edges = super::connect::edges(column.touch());
        (Some(column.id) != from)
            .then(|| (column.id, super::connect::nearest_side(edges, at.coords())))
    }

    /// The box holding block `block`, by its index in `boxes`.
    pub fn box_of(&self, block: usize) -> Option<usize> {
        self.boxes()
            .iter()
            .position(|column| column.blocks.contains(&block))
    }

    /// The box around every box `picked` names and every rectangle in
    /// `ink`, with `GROUP_PAD` to spare, or `None` when there is nothing to
    /// hold.
    pub fn group_bounds(
        &self,
        picked: impl Fn(BoxId) -> bool,
        ink: impl IntoIterator<Item = PageRect>,
    ) -> Option<PageRect> {
        let mut bounds = self
            .boxes()
            .iter()
            .filter(|column| picked(column.id))
            .map(|column| column.touch())
            .chain(ink.into_iter().map(|rect| rect.0));
        let first = bounds.next()?;
        Some(PageRect(
            bounds.fold(first, |all, b| all.union(&b)).dilate(GROUP_PAD),
        ))
    }

    /// The measured lines of `lines` that `view` shows, in flow order, each
    /// with the slot of its control.
    pub fn control_lines(&self, view: &ViewMap, lines: Lines) -> Vec<ControlLine> {
        let carries = |marker: Marker| match lines {
            Lines::Checks => matches!(marker, Marker::Check { .. }),
            Lines::All => true,
        };
        let (top, bottom) = (view.top, view.top + view.height());
        let gap = view.page_length(CONTROL_GAP);
        let side = view.page_length(CONTROL_SIDE);
        let pieces: Vec<(&Piece, Pixels, Pixels)> = match &self.ground {
            Ground::Sheets(sheets) => self
                .visible(top, bottom)
                .map(|piece| (piece, px(0.), sheets.paper.text_width()))
                .collect(),
            Ground::Canvas(columns) => self
                .boxes_reaching(view, gap + side)
                .into_iter()
                .flat_map(|ix| {
                    let column = &columns[ix];
                    self.pieces[column.blocks.start..column.spare.start]
                        .iter()
                        .map(move |piece| {
                            // The control sits right of what the box shows,
                            // and its band reaches out from its outline.
                            let right = column.touch().right() - piece.origin.x;
                            (piece, column.outline().left(), right)
                        })
                })
                .collect(),
        };
        let mut lines: Vec<ControlLine> = vec![];
        for (piece, left, width) in pieces {
            let placed = &self.blocks[piece.block];
            let Some(layout) = placed.layout().filter(|_| carries(placed.marker)) else {
                continue;
            };
            if !self.settled_block(piece.block) {
                continue;
            }
            let height = layout.line_height();
            let right = piece.origin.x + width;
            let band = match &self.ground {
                Ground::Sheets(sheets) => Bounds::new(
                    point(px(0.), piece.origin.y),
                    size(sheets.paper.size.width, self.piece_height(piece)),
                ),
                Ground::Canvas(_) => Bounds::new(
                    point(left, piece.origin.y),
                    size(right + gap + side - left, self.piece_height(piece)),
                ),
            };
            let slot = (piece.rows.end == layout.rows().len()).then(|| {
                let row = piece.origin.y + height * (piece.rows.len() - 1) as f32;
                PageRect(Bounds::new(
                    point(right + gap, row + (height - side) / 2.),
                    size(side, side),
                ))
            });
            match lines.last_mut() {
                Some(line) if line.block == piece.block => {
                    line.bands.push(PageRect(band));
                    line.slot = line.slot.or(slot);
                }
                _ => lines.push(ControlLine {
                    block: piece.block,
                    bands: vec![PageRect(band)],
                    slot,
                }),
            }
        }
        lines
    }

    /// The code panels of the settled, measured pieces `view` shows, in
    /// flow order on Pages and in paint order on a canvas.
    pub fn code_panels(&self, view: &ViewMap) -> Vec<CodePanel> {
        let pieces: Vec<&Piece> = match &self.ground {
            Ground::Sheets(_) => self.visible(view.top, view.top + view.height()).collect(),
            Ground::Canvas(columns) => self
                .boxes_in(view)
                .into_iter()
                .flat_map(|ix| &self.pieces[columns[ix].blocks.clone()])
                .collect(),
        };
        pieces
            .into_iter()
            .filter(|piece| self.settled_block(piece.block))
            .filter(|piece| {
                self.blocks[piece.block]
                    .layout()
                    .is_some_and(|layout| layout.style.mono)
            })
            .filter_map(|piece| {
                let (bounds, first, _) = self.panel(piece)?;
                Some(CodePanel {
                    block: piece.block,
                    bounds: PageRect(bounds),
                    first,
                })
            })
            .collect()
    }

    /// The pieces a point can hit: every piece on Pages, and the pieces of
    /// the box under it on a canvas.
    fn pieces_at(&self, at: PagePoint) -> &[Piece] {
        match &self.ground {
            Ground::Sheets(_) => &self.pieces,
            Ground::Canvas(columns) => match self.box_at(at) {
                Some(ix) => &self.pieces[columns[ix].blocks.clone()],
                None => &[],
            },
        }
    }

    /// The top that shows as much of `desired` as the settle rule allows:
    /// the view's bottom never goes below `settled`.
    pub fn settle(&self, desired: Pixels, height: Pixels) -> Pixels {
        desired.min(self.settled() - height).max(px(0.))
    }

    /// The stale blocks with a piece in `top..bottom`.
    pub fn stale_in(&self, top: Pixels, bottom: Pixels) -> Vec<usize> {
        let mut blocks: Vec<usize> = self
            .visible(top, bottom)
            .map(|piece| piece.block)
            .filter(|&ix| matches!(self.blocks[ix].metrics, Metrics::Stale { .. }))
            .collect();
        blocks.dedup();
        blocks
    }

    /// The blocks with a piece in `top..bottom` that are not measured.
    pub fn unmeasured_in(&self, top: Pixels, bottom: Pixels) -> Vec<usize> {
        let mut blocks: Vec<usize> = self
            .visible(top, bottom)
            .map(|piece| piece.block)
            .filter(|&ix| self.blocks[ix].layout().is_none())
            .collect();
        blocks.dedup();
        blocks
    }

    fn pieces_of(&self, block: usize) -> impl Iterator<Item = &Piece> + '_ {
        let first = self.pieces.partition_point(|piece| piece.block < block);
        self.pieces[first..]
            .iter()
            .take_while(move |piece| piece.block == block)
    }

    fn piece_height(&self, piece: &Piece) -> Pixels {
        self.blocks[piece.block].span(piece.rows.clone())
    }

    /// The row of `piece` nearest a point `dy` below its top and `x` right
    /// of its text's left edge.
    fn row_in(&self, piece: &Piece, dy: Pixels, x: Pixels) -> usize {
        let placed = &self.blocks[piece.block];
        match placed.layout() {
            Some(layout) => layout.row_near(piece.rows.clone(), dy, x),
            None => {
                let ix = (dy / placed.style().line_height).floor().max(0.) as usize;
                piece.rows.start + ix.min(piece.rows.len() - 1)
            }
        }
    }

    /// Whether `piece` is a spare line that ends a canvas box, or the
    /// heading a note page's head stands for, which takes no room and no
    /// click or ink.
    fn spare(&self, piece: &Piece) -> bool {
        match &self.ground {
            Ground::Sheets(_) => self.blocks[piece.block].spare,
            Ground::Canvas(columns) => columns[piece.page].spare.contains(&piece.block),
        }
    }

    /// The pieces that overlap `top..bottom`, with a code block's padding.
    /// A page's hidden heading is never among them.
    fn visible(&self, top: Pixels, bottom: Pixels) -> impl Iterator<Item = &Piece> + '_ {
        let first = self.pieces.partition_point(|piece| {
            let pad = self.blocks[piece.block].style().pad;
            piece.origin.y + self.piece_height(piece) + pad < top
        });
        self.pieces[first..]
            .iter()
            .take_while(move |piece| {
                piece.origin.y - self.blocks[piece.block].style().pad <= bottom
            })
            .filter(move |piece| !self.spare(piece))
    }

    /// The top of `row` of `block`, from the piece that holds it. A row
    /// past the block's end resolves on its last row.
    fn row_top(&self, block: usize, row: usize) -> Option<Pixels> {
        let placed = self.blocks.get(block)?;
        let mut last = None;
        for piece in self.pieces_of(block) {
            if piece.rows.contains(&row) {
                return Some(piece.origin.y + placed.row_offset(piece.rows.start, row));
            }
            last = Some(piece);
        }
        let piece = last?;
        Some(piece.origin.y + placed.row_offset(piece.rows.start, piece.rows.end - 1))
    }

    /// The anchor that resolves to `y`: the last row in flow order whose top
    /// is at or above `y`, or the first row when `y` is above every row. So
    /// a `y` in a margin, a gap, or the space above a block belongs to the
    /// row above it.
    pub fn capture(&self, y: Pixels) -> ScrollAnchor {
        if y <= px(0.) {
            return ScrollAnchor::Start;
        }
        let after = self.pieces.partition_point(|piece| piece.origin.y <= y);
        let Some(piece) = self.pieces.get(after.saturating_sub(1)) else {
            return ScrollAnchor::Start;
        };
        let row = self.row_in(piece, y - piece.origin.y, px(0.));
        let placed = &self.blocks[piece.block];
        ScrollAnchor::Row {
            block: placed.id,
            row,
            dy: y - (piece.origin.y + placed.row_offset(piece.rows.start, row)),
        }
    }

    /// The viewport top an anchor names, or `None` when its block is gone.
    pub fn resolve(&self, anchor: ScrollAnchor) -> Option<Pixels> {
        match anchor {
            ScrollAnchor::Start => Some(px(0.)),
            ScrollAnchor::Row { block, row, dy } => {
                Some(self.row_top(self.index_of(block)?, row)? + dy)
            }
        }
    }

    /// The top-left of `row`'s text, from the piece that holds it.
    fn row_origin(&self, block: usize, row: usize) -> Option<Point<Pixels>> {
        let layout = self.blocks.get(block)?.layout()?;
        let piece = self
            .pieces_of(block)
            .find(|piece| piece.rows.contains(&row))?;
        Some(point(
            piece.origin.x + layout.style.inset,
            piece.origin.y + layout.row_offset(piece.rows.start, row),
        ))
    }

    fn caret_bounds(&self, at: Spot, affinity: Affinity) -> Option<Bounds<Pixels>> {
        let layout = self.blocks.get(at.block)?.layout()?;
        let row = layout.row_of(at.offset, affinity);
        let origin = self.row_origin(at.block, row)?;
        Some(Bounds::new(
            point(origin.x + layout.x_for(row, at.offset), origin.y),
            size(CARET_WIDTH, layout.line_height()),
        ))
    }

    pub fn caret_rect(&self, at: Spot, affinity: Affinity) -> Option<PageRect> {
        self.caret_bounds(at, affinity).map(PageRect)
    }

    /// Where an image shows when the caret at `at` picks it, which is at
    /// its one caret position. An image row never splits, so it is one
    /// piece.
    fn image_bounds(&self, at: Spot) -> Option<Bounds<Pixels>> {
        let image = self.blocks.get(at.block)?.layout()?.image()?;
        let piece = self.pieces_of(at.block).next()?;
        (at.offset == 0).then(|| Bounds::new(piece.origin, image.size))
    }

    pub fn picked_image(&self, at: Spot) -> Option<PageRect> {
        self.image_bounds(at).map(PageRect)
    }

    /// Whether `at` is in the empty space below a note page's last block.
    pub fn below_end(&self, at: PagePoint) -> bool {
        if !matches!(self.ground, Ground::Sheets(_)) {
            return false;
        }
        let Some(last) = self.pieces.last() else {
            return false;
        };
        let pad = self.blocks[last.block].style().pad;
        at.0.y > last.origin.y + self.piece_height(last) + pad
    }

    /// The Pages image block whose picture is under `at`, if any.
    pub fn image_at(&self, at: PagePoint) -> Option<usize> {
        let (spot, _) = self.hit(at)?;
        let picked = Spot {
            block: spot.block,
            offset: 0,
        };
        self.image_bounds(picked)
            .filter(|bounds| bounds.contains(&at.0))
            .map(|_| spot.block)
    }

    /// Where an image dragged to `at` on Pages lands: right before block
    /// `before`, or after the last block when it is `None`, and the line
    /// across the text column that shows it, in the gap above `before` or
    /// below the last block. A point above the middle of a block's first
    /// row lands before it, and one lower down in it lands after it.
    pub fn image_drop(&self, at: PagePoint) -> Option<(Option<usize>, PageRect)> {
        let Ground::Sheets(sheets) = &self.ground else {
            return None;
        };
        let y = at.0.y;
        // Never above a page's hidden title heading.
        let mut shown = self.pieces.iter().filter(|piece| !self.spare(piece));
        let before = shown.find_map(|piece| {
            let height = self.piece_height(piece);
            if y >= piece.origin.y + height {
                return None;
            }
            let first_half = piece.rows.start == 0 && y < piece.origin.y + height / 2.;
            Some(if first_half {
                piece.block
            } else {
                piece.block + 1
            })
        });
        let before = before.filter(|block| *block < self.blocks.len());
        let line_y = match before {
            Some(block) => {
                let piece = self.pieces_of(block).next()?;
                let style = self.blocks[block].style();
                piece.origin.y - style.pad - style.before / 2.
            }
            None => {
                let last = self.pieces.last()?;
                let style = self.blocks[last.block].style();
                last.origin.y + self.piece_height(last) + style.pad + IMAGE_DROP_LINE
            }
        };
        let paper = sheets.paper;
        let line = Bounds::new(
            point(paper.margin, line_y - IMAGE_DROP_LINE / 2.),
            size(paper.text_width(), IMAGE_DROP_LINE),
        );
        Some((before, PageRect(line)))
    }

    /// Whether `at` is on the corner handle of the image the caret at
    /// `picked` picks. Tested before `hit`, which would place the caret.
    pub fn image_handle_at(&self, at: PagePoint, picked: Spot, view: &ViewMap) -> bool {
        let Some(image) = self.image_bounds(picked) else {
            return false;
        };
        let reach = IMAGE_HANDLE_REACH / view.zoom / 2.;
        let corner = image.bottom_right();
        (at.0.x - corner.x).abs() <= reach && (at.0.y - corner.y).abs() <= reach
    }

    /// The box around a range's carets, for the IME candidate window. It
    /// spans a page gap when the range crosses a break.
    pub fn range_bounds(&self, start: Spot, end: Option<Spot>) -> Option<PageRect> {
        let start = self.caret_bounds(start, Affinity::Downstream)?;
        let end = end
            .and_then(|end| self.caret_bounds(end, Affinity::Upstream))
            .unwrap_or(start);
        let left = start.left().min(end.left());
        let right = start.left().max(end.left()).max(left + px(1.));
        let bottom = start.bottom().max(end.bottom());
        Some(PageRect(Bounds::new(
            point(left, start.top()),
            size(right - left, bottom - start.top()),
        )))
    }

    /// One rectangle per selected row fragment of `piece`.
    /// Whether `at` is on the text of `bytes` in block `block`, as a
    /// selection of it would tint.
    pub fn covers(&self, at: PagePoint, block: usize, bytes: Range<u32>) -> bool {
        let (start, end) = (
            Spot {
                block,
                offset: bytes.start,
            },
            Spot {
                block,
                offset: bytes.end,
            },
        );
        self.pieces_of(block).any(|piece| {
            self.selection_rects(piece, start, end)
                .iter()
                .any(|rect| rect.contains(&at.0))
        })
    }

    fn selection_rects(&self, piece: &Piece, start: Spot, end: Spot) -> Vec<Bounds<Pixels>> {
        let mut rects = vec![];
        if piece.block < start.block || piece.block > end.block {
            return rects;
        }
        let Some(layout) = self.blocks[piece.block].layout() else {
            return rects;
        };
        // A selection takes a face whole, since only one side of it shows.
        if layout.face.is_some() {
            rects.extend(self.panel(piece).map(|(frame, ..)| frame));
            return rects;
        }
        if let Some(image) = layout.image() {
            // A range covers an image when it starts at or before it and
            // ends after it, and then the image is tinted whole. As in the
            // model's delete, the end counts as after the last block.
            let last = piece.block + 1 == self.blocks.len();
            if piece.block < end.block || (last && start.block < piece.block) {
                rects.push(Bounds::new(piece.origin, image.size));
            }
            return rects;
        }
        let from = if piece.block == start.block {
            start.offset
        } else {
            0
        };
        let to = if piece.block == end.block {
            end.offset
        } else {
            u32::MAX
        };
        for row in piece.rows.clone() {
            let bytes = &layout.rows()[row].bytes;
            let lo = from.max(bytes.start);
            let hi = to.min(bytes.end);
            let continues = to > bytes.end;
            if lo > hi || (lo == hi && !continues) || from > bytes.end {
                continue;
            }
            let origin = point(
                piece.origin.x + layout.style.inset,
                piece.origin.y + layout.row_offset(piece.rows.start, row),
            );
            if !layout.rows()[row].cells.is_empty() {
                // A row with right-to-left text: the selected clusters
                // wherever they stand, then the break at the row's end.
                let mut spans = crate::rows::spans(layout.rows(), row, lo, hi);
                if continues {
                    let end = layout.x_for(row, bytes.end);
                    spans.push(end..end + BREAK_WIDTH);
                }
                rects.extend(spans.into_iter().map(|span| {
                    Bounds::new(
                        point(origin.x + span.start, origin.y),
                        size(span.end - span.start, layout.line_height()),
                    )
                }));
                continue;
            }
            let left = layout.x_for(row, lo);
            let right = layout.x_for(row, hi) + if continues { BREAK_WIDTH } else { px(0.) };
            rects.push(Bounds::new(
                point(origin.x + left, origin.y),
                size(right - left, layout.line_height()),
            ));
        }
        rects
    }

    /// The row nearest `y` among `pieces`, which are in flow order: the row
    /// under it, or the nearer of the rows around a margin or a gap.
    /// `x` gives each piece the point's x from its text's left edge, which
    /// picks the column in a table.
    fn nearest_row<'a>(
        &self,
        pieces: impl Iterator<Item = &'a Piece>,
        y: Pixels,
        x: impl Fn(&Piece) -> Pixels,
    ) -> Option<(&'a Piece, usize)> {
        let mut best: Option<(&Piece, usize, Pixels)> = None;
        for piece in pieces {
            let top = piece.origin.y;
            let bottom = top + self.piece_height(piece);
            let (row, distance) = if y < top {
                (self.row_in(piece, px(0.), x(piece)), top - y)
            } else if y >= bottom {
                let last = bottom - top - px(0.5);
                (self.row_in(piece, last, x(piece)), y - bottom)
            } else {
                (self.row_in(piece, y - top, x(piece)), px(0.))
            };
            if best.is_none_or(|(_, _, d)| distance < d) {
                best = Some((piece, row, distance));
            }
            if top > y {
                break;
            }
        }
        best.map(|(piece, row, _)| (piece, row))
    }

    /// The caret position nearest a point: the row under it, or the nearest
    /// measured row when it falls between or beyond pieces, in a margin or
    /// in a gap between sheets.
    /// On a canvas only the box under the point counts.
    pub fn hit(&self, at: PagePoint) -> Option<(Spot, Affinity)> {
        self.hit_among(self.pieces_at(at), at)
    }

    /// The caret position nearest a point among the pieces of `blocks`
    /// only, so a drag that leaves a text box keeps selecting in it.
    pub fn hit_in(&self, at: PagePoint, blocks: Range<usize>) -> Option<(Spot, Affinity)> {
        let from = self
            .pieces
            .partition_point(|piece| piece.block < blocks.start);
        let to = self
            .pieces
            .partition_point(|piece| piece.block < blocks.end);
        self.hit_among(&self.pieces[from..to], at)
    }

    fn hit_among(&self, pieces: &[Piece], at: PagePoint) -> Option<(Spot, Affinity)> {
        let measured = pieces
            .iter()
            .filter(|piece| self.blocks[piece.block].layout().is_some() && !self.spare(piece));
        let at = at.0;
        let inset = |piece: &Piece| self.blocks[piece.block].style().inset;
        let (piece, row) = self.nearest_row(measured, at.y, |p| at.x - p.origin.x - inset(p))?;
        let layout = self.blocks[piece.block].layout()?;
        let x = at.x - piece.origin.x - layout.style.inset;
        let (offset, affinity) = layout.offset_at(row, x);
        Some((
            Spot {
                block: piece.block,
                offset,
            },
            affinity,
        ))
    }

    /// Where a caret lands `distance` below the middle of its row, or above
    /// it when `distance` is negative, aiming at `goal_x` from the block's
    /// left edge as Up and Down do, among the pieces of `blocks`: every
    /// block on Pages, a text box's on a canvas. The target row is the one
    /// nearest that y, measured or not, so the caret never lands on a
    /// distant measured row while the near one is only a guess.
    pub fn landing(
        &self,
        from: Spot,
        affinity: Affinity,
        goal_x: Pixels,
        distance: Pixels,
        blocks: Range<usize>,
    ) -> Landing {
        let Some(caret) = self.caret_bounds(from, affinity) else {
            return Landing::Measure(from.block);
        };
        let from = self
            .pieces
            .partition_point(|piece| piece.block < blocks.start);
        let to = self
            .pieces
            .partition_point(|piece| piece.block < blocks.end);
        // A page's hidden heading is no row to land on. A canvas box's spare
        // lines still are.
        let sheets = matches!(self.ground, Ground::Sheets(_));
        let pieces: Vec<&Piece> = self.pieces[from..to]
            .iter()
            .filter(|piece| !(sheets && self.spare(piece)))
            .collect();
        let y = caret.top() + caret.size.height / 2. + distance;
        let inset = |piece: &Piece| self.blocks[piece.block].style().inset;
        let Some((piece, row)) = self.nearest_row(pieces.iter().copied(), y, |p| goal_x - inset(p))
        else {
            return Landing::Start;
        };
        let Some(layout) = self.blocks[piece.block].layout() else {
            return Landing::Measure(piece.block);
        };
        if pieces.first().is_some_and(|first| y < first.origin.y) {
            return Landing::Start;
        }
        if pieces
            .last()
            .is_some_and(|last| y >= last.origin.y + self.piece_height(last))
        {
            return Landing::End;
        }
        let (offset, affinity) = layout.offset_at(row, goal_x - layout.style.inset);
        Landing::At(
            Spot {
                block: piece.block,
                offset,
            },
            affinity,
        )
    }

    /// The checkbox of a measured checklist block, on its first row.
    fn checkbox(&self, block: usize) -> Option<Bounds<Pixels>> {
        let placed = self.blocks.get(block)?;
        if !matches!(placed.marker, Marker::Check { .. }) {
            return None;
        }
        let layout = placed.layout()?;
        let piece = self.pieces_of(block).next()?;
        let side = CHECKBOX * layout.style.scale;
        Some(Bounds::new(
            point(
                piece.origin.x + layout.style.indent + px(4.) * layout.style.scale,
                piece.origin.y + (layout.line_height() - side) / 2.,
            ),
            size(side, side),
        ))
    }

    /// The colour a box's text takes where it isn't the text's own: `None`
    /// on Pages, in a box with the text's colour, and in a code block,
    /// whose colours are its own.
    fn text_tint(&self, piece: &Piece) -> Option<Tint> {
        let Ground::Canvas(columns) = &self.ground else {
            return None;
        };
        let tint = columns.get(piece.page)?.text.color;
        let code = self.blocks[piece.block].style().mono;
        (tint != Tint::Text && !code).then_some(tint)
    }

    /// The colour the text of block `block` takes, as `text_tint` gives it.
    pub(super) fn block_tint(&self, block: usize) -> Option<Tint> {
        self.pieces_of(block)
            .next()
            .and_then(|piece| self.text_tint(piece))
    }

    /// The checklist block whose checkbox is at `at`, with a little slack.
    /// On a canvas only the box under the point counts.
    pub fn checkbox_at(&self, at: PagePoint) -> Option<usize> {
        let pieces = self.pieces_at(at);
        let at = at.0;
        // Every line that starts near the point is tried, not only the
        // lowest: a press on the lower half of a box is within a box's
        // height of the next line's start, whose own box it misses.
        pieces
            .iter()
            .rev()
            .filter(|piece| piece.rows.start == 0 && piece.origin.y <= at.y + CHECKBOX)
            .find_map(|piece| {
                self.checkbox(piece.block)
                    .filter(|bounds| bounds.dilate(px(3.)).contains(&at))
                    .map(|_| piece.block)
            })
    }

    /// Where a stroke may start at `at`: the sheet under it on Pages, and
    /// anywhere on a canvas.
    pub fn drawable_at(&self, at: PagePoint) -> Option<Drawable> {
        match &self.ground {
            Ground::Sheets(_) => self.sheet_at(at).map(Drawable::Sheet),
            Ground::Canvas(_) => Some(Drawable::Canvas),
        }
    }

    /// What `view` shows the ink of: the sheets in view on Pages, and the
    /// rectangle in view on a canvas.
    pub fn ink_in_view(&self, view: &ViewMap) -> InkInView {
        match &self.ground {
            Ground::Sheets(_) => InkInView::Sheets(self.pages_in(view)),
            Ground::Canvas(_) => InkInView::Bounds(PageRect(view.page_bounds())),
        }
    }

    /// The sheet under `at`, not counting the desk around and between them.
    /// `None` on a canvas.
    pub fn sheet_at(&self, at: PagePoint) -> Option<usize> {
        let Sheets { paper, pages, .. } = self.sheets()?;
        let page = paper.page_at(at.0.y, *pages);
        let sheet = paper.sheet(page);
        let inside = at.0.x >= sheet.left()
            && at.0.x < sheet.right()
            && at.0.y >= sheet.top()
            && at.0.y < sheet.bottom();
        inside.then_some(page)
    }

    /// The sheet under `at`, or the one above the gap or desk that holds
    /// it. Pages only, so 0 on a canvas.
    pub fn sheet_near(&self, at: PagePoint) -> usize {
        self.sheets()
            .map_or(0, |sheets| sheets.paper.page_at(at.0.y, sheets.pages))
    }

    /// The sheets `view` shows any part of. None on a canvas.
    pub fn pages_in(&self, view: &ViewMap) -> Range<usize> {
        let Some(Sheets { paper, pages, .. }) = self.sheets() else {
            return 0..0;
        };
        let first = paper.page_at(view.top, *pages);
        let last = paper.page_at(view.top + view.height(), *pages);
        first..last + 1
    }

    /// The blocks with a piece on any of `pages`.
    pub fn blocks_on(&self, pages: Range<usize>) -> Range<usize> {
        let from = self
            .pieces
            .partition_point(|piece| piece.page < pages.start);
        let to = self.pieces.partition_point(|piece| piece.page < pages.end);
        match (
            self.pieces.get(from),
            to.checked_sub(1).map(|ix| &self.pieces[ix]),
        ) {
            (Some(first), Some(last)) if from < to => first.block..last.block + 1,
            _ => 0..0,
        }
    }

    /// A point given from a sheet's top-left corner, as `--replay` names
    /// one, or `None` past the last sheet and on a canvas.
    pub fn sheet_point(&self, page: usize, x: f32, y: f32) -> Option<PagePoint> {
        let Sheets { paper, pages, .. } = self.sheets()?;
        (page < *pages).then(|| {
            let sheet = paper.sheet(page);
            PagePoint(point(sheet.left() + px(x), sheet.top() + px(y)))
        })
    }

    /// `at` measured from the top-left corner of sheet `page`, as
    /// `--report-ink` prints it, or from the origin on a canvas.
    pub fn on_sheet(&self, page: usize, at: PagePoint) -> [f32; 2] {
        let corner = self
            .sheets()
            .map_or(Point::default(), |sheets| sheets.paper.sheet(page).origin);
        at.from(PagePoint(corner))
    }

    /// The measured, settled rows on sheet `page` in flow order, each with
    /// its piece and its line box from the text's left edge to the row's
    /// end.
    fn sheet_rows(&self, page: usize) -> impl Iterator<Item = SheetRow<'_>> + '_ {
        let from = self.pieces.partition_point(|piece| piece.page < page);
        let to = self.pieces.partition_point(|piece| piece.page <= page);
        self.pieces[from..to]
            .iter()
            .filter(|piece| self.settled_block(piece.block) && !self.spare(piece))
            .filter_map(|piece| Some((piece, self.blocks[piece.block].layout()?.as_ref())))
            .flat_map(|(piece, layout)| {
                piece.rows.clone().map(move |row| {
                    // An image's one row is the image, so ink drawn over
                    // any of it, not only over its top line, rides it.
                    let height = layout
                        .image()
                        .map_or(layout.line_height(), |image| image.size.height);
                    let end = layout.line_width(row);
                    let line = Bounds::new(
                        point(
                            piece.origin.x + layout.style.inset,
                            piece.origin.y + layout.row_offset(piece.rows.start, row),
                        ),
                        size(end, height),
                    );
                    (piece, layout, row, line)
                })
            })
    }

    /// The row on sheet `page` nearest `y`, by its line box. A tie goes to
    /// the row above.
    fn nearest_on_sheet(&self, page: usize, y: Pixels) -> Option<SheetRow<'_>> {
        let distance = |line: &Bounds<Pixels>| {
            if y < line.top() {
                line.top() - y
            } else if y > line.bottom() {
                y - line.bottom()
            } else {
                px(0.)
            }
        };
        let mut best: Option<(SheetRow<'_>, Pixels)> = None;
        for found in self.sheet_rows(page) {
            let d = distance(&found.3);
            if best.as_ref().is_none_or(|(_, b)| d < *b) {
                best = Some((found, d));
            }
        }
        best.map(|(found, _)| found)
    }

    /// What a stroke drawn on sheet `page` with `bounds` attaches to: the
    /// character nearest the centre when the bounds touch a row's line box
    /// there, else the first character of the row nearest the centre. A
    /// sheet without measured rows uses the last measured row.
    pub fn anchor_ink(&self, page: usize, bounds: PageRect) -> Option<InkSpot> {
        let bounds = bounds.0;
        let centre = bounds.center();
        let over_text = self
            .sheet_rows(page)
            .any(|(.., line)| line.intersects(&bounds));
        let Some((piece, layout, row, line)) = self.nearest_on_sheet(page, centre.y) else {
            let piece = self
                .pieces
                .iter()
                .rev()
                .find(|piece| self.blocks[piece.block].layout().is_some())?;
            let layout = self.blocks[piece.block].layout()?;
            return Some(InkSpot::Margin(Spot {
                block: piece.block,
                offset: layout.rows()[piece.rows.end - 1].bytes.start,
            }));
        };
        if !over_text {
            return Some(InkSpot::Margin(Spot {
                block: piece.block,
                offset: layout.rows()[row].bytes.start,
            }));
        }
        Some(nearest_character((piece, layout, row, line), centre))
    }

    /// What a stroke drawn on a canvas with `bounds` follows when the
    /// bounds touch the line box of a row in a box: the character nearest
    /// the centre, by the rule `anchor_ink` follows on a sheet, run on the
    /// rows of the topmost such box. `None` when they touch no row, so the
    /// stroke stays on the bare canvas.
    pub fn anchor_on_canvas(&self, bounds: PageRect) -> Option<InkSpot> {
        let bounds = bounds.0;
        let boxes = self.boxes();
        let top = (0..boxes.len())
            .filter(|&ix| {
                self.sheet_rows(ix)
                    .any(|(.., line)| line.intersects(&bounds))
            })
            .max_by_key(|&ix| boxes[ix].seq)?;
        let centre = bounds.center();
        Some(nearest_character(
            self.nearest_on_sheet(top, centre.y)?,
            centre,
        ))
    }

    /// Where an anchor resolves: for `Text`, the caret's x at the
    /// character's leading edge and the top of its row's line box; for
    /// `Margin`, the text area's left edge and the top of the row that
    /// holds the spot; for `Canvas`, its place. `None` while the block isn't
    /// measured or sits at or below the frontier, so ink waits for its text
    /// like the text does, and for `Margin` on a canvas, which has no
    /// margin.
    pub fn ink_origin(&self, spot: InkSpot) -> Option<InkOrigin> {
        let at = match spot {
            InkSpot::Text(at) | InkSpot::Margin(at) => at,
            InkSpot::Canvas(at) => {
                return Some(InkOrigin {
                    on: InkOn::Canvas,
                    at,
                });
            }
        };
        if !self.settled_block(at.block) {
            return None;
        }
        let layout = self.blocks.get(at.block)?.layout()?;
        let row = layout.row_of(at.offset, Affinity::Downstream);
        let piece = self
            .pieces_of(at.block)
            .find(|piece| piece.rows.contains(&row))?;
        let top = piece.origin.y + layout.row_offset(piece.rows.start, row);
        let x = match spot {
            InkSpot::Margin(_) => self.sheets()?.paper.margin,
            _ => piece.origin.x + layout.style.inset + layout.x_for(row, at.offset),
        };
        let on = match &self.ground {
            Ground::Sheets(_) => InkOn::Sheet(piece.page),
            Ground::Canvas(_) => InkOn::Box(piece.page),
        };
        Some(InkOrigin {
            on,
            at: PagePoint(point(x, top)),
        })
    }

    /// A code block's background or a card's frame on one piece: padded
    /// and rounded at the block's real ends, square and flush where a page
    /// break cuts it.
    fn panel(&self, piece: &Piece) -> Option<(Bounds<Pixels>, bool, bool)> {
        let layout = self.blocks[piece.block].layout()?;
        let pad = layout.style.pad;
        if pad <= px(0.) {
            return None;
        }
        let first = piece.rows.start == 0;
        let last = piece.rows.end == layout.rows().len();
        let above = if first { pad } else { px(0.) };
        let below = if last { pad } else { px(0.) };
        let width = match &self.ground {
            Ground::Sheets(sheets) => sheets.paper.text_width(),
            Ground::Canvas(columns) => columns[piece.page].bounds.size.width,
        };
        let bounds = Bounds::new(
            point(piece.origin.x, piece.origin.y - above),
            size(width, above + self.piece_height(piece) + below),
        );
        Some((bounds, first, last))
    }

    /// A card's frame on one piece, and the first row of each of its parts
    /// that is on it.
    fn card_piece(&self, piece: &Piece) -> Option<CardPiece> {
        let layout = self.blocks[piece.block].layout()?;
        let card = layout.card?;
        let (frame, top, bottom) = self.panel(piece)?;
        let question = (Part::Question, 0, card.blank_question);
        let answer = card
            .answer
            .map(|answer| (Part::Answer, answer.first, answer.blank));
        let parts = [Some(question), answer]
            .into_iter()
            .flatten()
            .filter(|(_, first, _)| piece.rows.contains(first))
            .map(|(part, first, blank)| PartRow {
                part,
                top: piece.origin.y + layout.row_offset(piece.rows.start, first),
                blank,
            })
            .collect();
        let dress = layout
            .dress
            .is_some()
            .then(|| self.dressed(piece, layout, frame, top, bottom));
        Some(CardPiece {
            frame,
            top,
            bottom,
            parts,
            dress,
        })
    }

    /// A page card's editable form dressed as the design's, on `piece`,
    /// whose frame is `frame`.
    fn dressed(
        &self,
        piece: &Piece,
        layout: &BlockLayout,
        frame: Bounds<Pixels>,
        top: bool,
        bottom: bool,
    ) -> Dressed {
        let style = &layout.style;
        let line = style.line_height;
        let edge = px(1.) * style.scale;
        let y = |row: usize| piece.origin.y + layout.row_offset(piece.rows.start, row);
        let left = frame.left() + FIELD_INSET * style.scale;
        let right = frame.right() - FIELD_INSET * style.scale;
        let field = |from: Pixels, to: Pixels| {
            Bounds::from_corners(point(left, from - edge), point(right, to + edge))
        };
        let count = layout.rows().len();
        let card = layout.card.unwrap_or(super::layout::CardRows {
            blank_question: true,
            answer: None,
        });
        let question_end = layout.answer_first().unwrap_or(count);
        let question = field(y(0), y(question_end - 1) + line);
        let answer = match card.answer {
            Some(answer) => field(y(answer.first), y(count - 1) + line),
            None => {
                let mid = layout.dress.map_or(px(0.), |dress| dress.mid);
                let from = question.bottom() + mid - edge * 2.;
                field(from + edge, from + edge + line)
            }
        };
        let blank_answer = card.answer.is_none_or(|answer| answer.blank);
        let fields = [
            (Part::Question, question, card.blank_question, 0),
            (
                Part::Answer,
                answer,
                blank_answer,
                question_end.min(count - 1),
            ),
        ]
        .into_iter()
        .filter(|(.., row)| piece.rows.contains(row))
        .map(|(part, bounds, blank, _)| Field {
            part,
            bounds,
            blank,
        })
        .collect();
        let strip = top.then(|| card_face::page_header(frame, style.pad + line));
        let done = bottom.then(|| {
            Bounds::new(
                point(left, answer.bottom() + DONE_GAP * style.scale),
                size(
                    DONE_SIZE.width * style.scale,
                    DONE_SIZE.height * style.scale,
                ),
            )
        });
        Dressed {
            strip,
            fields,
            done,
        }
    }

    /// A card's face on one piece, when `piece` shows one.
    fn face_piece(&self, piece: &Piece) -> Option<FacePiece> {
        let layout = self.blocks[piece.block].layout()?;
        let rows = layout.face?;
        let (frame, top, bottom) = self.panel(piece)?;
        let row_top = |row: usize| {
            piece
                .rows
                .contains(&row)
                .then(|| piece.origin.y + layout.line_height() * (row - piece.rows.start) as f32)
        };
        let band = rows.band.and_then(row_top).map(|top| {
            Bounds::new(
                point(frame.left(), top),
                size(frame.size.width, layout.line_height()),
            )
        });
        // A page card's strip sits on its header row, its first.
        let (header, close) = match (rows.band, row_top(0)) {
            (Some(_), Some(_)) if top => {
                let (strip, close) =
                    card_face::page_header(frame, layout.style.pad + layout.line_height());
                (Some(strip), Some(close))
            }
            _ => (None, None),
        };
        Some(FacePiece {
            frame,
            top,
            bottom,
            rows,
            text_top: row_top(rows.first),
            band,
            header,
            close,
        })
    }

    /// Each page card's band, by block index, for a replay to press.
    pub fn face_bands(&self) -> Vec<(usize, PageRect)> {
        self.pieces
            .iter()
            .filter_map(|piece| Some((piece.block, PageRect(self.face_piece(piece)?.band?))))
            .collect()
    }

    /// Whether the frame is a note page's sheets, not a canvas.
    pub fn on_sheets(&self) -> bool {
        matches!(self.ground, Ground::Sheets(_))
    }

    /// The card whose band, which shows or hides a page card's answer, is
    /// under `at`, by block index.
    pub fn face_band_at(&self, at: PagePoint) -> Option<usize> {
        let over = |piece: &&Piece| {
            self.face_piece(piece)
                .and_then(|face| face.band)
                .is_some_and(|band| band.contains(&at.0))
        };
        let piece = match &self.ground {
            Ground::Sheets(_) => self.visible(at.0.y, at.0.y).find(over),
            Ground::Canvas(_) => self.pieces_at(at).iter().find(over),
        };
        piece.map(|piece| piece.block)
    }

    /// The page card whose `×` is under `at`, by block index: on its face,
    /// or on the strip of its editable form.
    pub fn face_close_at(&self, at: PagePoint) -> Option<usize> {
        let over = |piece: &&Piece| {
            let dressed = || self.card_piece(piece)?.dress?.strip.map(|(_, close)| close);
            self.face_piece(piece)
                .and_then(|face| face.close)
                .or_else(dressed)
                .is_some_and(|close| close.contains(&at.0))
        };
        let piece = match &self.ground {
            Ground::Sheets(_) => self.visible(at.0.y, at.0.y).find(over),
            Ground::Canvas(_) => self.pieces_at(at).iter().find(over),
        };
        piece.map(|piece| piece.block)
    }

    /// The page card whose Done button is under `at`, by block index.
    pub fn card_done_at(&self, at: PagePoint) -> Option<usize> {
        let over = |piece: &&Piece| {
            self.card_piece(piece)
                .and_then(|card| card.dress?.done)
                .is_some_and(|done| done.contains(&at.0))
        };
        self.visible(at.0.y, at.0.y)
            .find(over)
            .map(|piece| piece.block)
    }

    /// Card `block`'s Done button, while it is written in on a page.
    pub fn card_done(&self, block: usize) -> Option<PageRect> {
        self.pieces_of(block)
            .find_map(|piece| self.card_piece(piece)?.dress?.done)
            .map(PageRect)
    }

    /// The card whose face is under `at`, by block index.
    pub fn face_at(&self, at: PagePoint) -> Option<usize> {
        let over = |piece: &&Piece| {
            self.face_piece(piece)
                .is_some_and(|face| face.frame.contains(&at.0))
        };
        let piece = match &self.ground {
            Ground::Sheets(_) => self.visible(at.0.y, at.0.y).find(over),
            Ground::Canvas(_) => self.pieces_at(at).iter().find(over),
        };
        piece.map(|piece| piece.block)
    }

    /// Each face in flow order, for `--report-pages`. `picked` is the card
    /// the keys act on, by block index.
    pub fn card_faces(&self, picked: Option<usize>) -> Vec<CardFaceLine> {
        self.pieces
            .iter()
            .filter_map(|piece| {
                let face = self.face_piece(piece)?;
                Some(CardFaceLine {
                    block: piece.block,
                    page: piece.page,
                    rows: piece.rows.clone(),
                    answer: face.rows.side == flumen_model::Side::Answer,
                    blank: face.rows.answer.map_or(face.rows.blank, |(_, blank)| blank),
                    picked: picked == Some(piece.block),
                    band: face.rows.band,
                })
            })
            .collect()
    }

    /// Each image on a card's face, by the card's block index, with where
    /// it may show, in page units: under the line it is in, as wide as the
    /// face's text and `FACE_IMAGE_ROWS` rows tall.
    pub fn face_images(&self) -> Vec<(usize, Bounds<Pixels>, ImageHash)> {
        let mut found = vec![];
        for piece in &self.pieces {
            let (Some(face), Some(layout)) =
                (self.face_piece(piece), self.blocks[piece.block].layout())
            else {
                continue;
            };
            let style = &layout.style;
            let left = piece.origin.x + style.inset;
            let right = face.frame.right() - style.right;
            let line = layout.line_height();
            let gap = line / 4.;
            for (row, hash) in &layout.face_images {
                if !piece.rows.contains(row) {
                    continue;
                }
                let top = piece.origin.y + line * (row - piece.rows.start) as f32 + gap;
                let bounds = Bounds::new(
                    point(left, top),
                    size(
                        (right - left).max(px(1.)),
                        line * FACE_IMAGE_ROWS as f32 - gap * 2.,
                    ),
                );
                found.push((piece.block, bounds, *hash));
            }
        }
        found
    }

    pub fn image_pieces(&self) -> Vec<ImagePiece> {
        self.pieces
            .iter()
            .filter(|piece| self.settled_block(piece.block))
            .filter_map(|piece| {
                let image = self.blocks[piece.block].layout()?.image()?;
                let bounds = Bounds::new(piece.origin, image.size);
                Some(ImagePiece {
                    block: piece.block,
                    on: piece.page,
                    bounds,
                    at: self.on_sheet(piece.page, PagePoint(piece.origin)),
                    hash: image.hash,
                })
            })
            .collect()
    }

    /// Each card piece in flow order, as the painter draws it, for
    /// `--report-pages`.
    pub fn card_pieces(&self) -> Vec<CardPieceLine> {
        self.pieces
            .iter()
            .filter_map(|piece| {
                let card = self.card_piece(piece)?;
                Some(CardPieceLine {
                    block: piece.block,
                    page: piece.page,
                    rows: piece.rows.clone(),
                    top: card.top,
                    bottom: card.bottom,
                    question: card.shown(Part::Question),
                    answer: card.shown(Part::Answer),
                })
            })
            .collect()
    }

    /// Paints the desk, the sheets in view, and on each sheet its code
    /// panels, inline-code backgrounds, selection, text, and the ink in
    /// view, then the caret. A canvas paints its boxes in view on the bare
    /// surface instead.
    /// Stale and estimated pieces paint as empty paper, and so does every
    /// piece at or below the frontier, whose place can still move.
    /// Paints the frame, and returns how long its ink, its text, and its
    /// images took, the images only when any showed.
    pub fn paint(
        &self,
        view: &ViewMap,
        overlay: &Overlay,
        ink: &[PlacedInk],
        theme: &Theme,
        window: &mut Window,
    ) -> Option<(Duration, Duration, Option<Duration>)> {
        let paper = match &self.ground {
            Ground::Sheets(sheets) => sheets.paper,
            Ground::Canvas(_) => return Some(self.paint_canvas(view, overlay, ink, theme, window)),
        };
        let flow = paper.flow;
        window.paint_quad(fill(
            view.viewport,
            if flow { theme.background } else { theme.desk },
        ));
        if flow {
            // The head keeps the room the line under it took, with no line,
            // so the head and its cover read as one piece.
            // An empty page says where to start, faint, on its first line.
            if let Some((origin, style)) = self.empty_start() {
                let words = label(tr("Start writing\u{2026}").into(), style.font_size, window);
                let at = Place {
                    origin: view.point(origin),
                    line_height: style.line_height,
                    zoom: view.zoom,
                    text_zoom: view.text_zoom,
                };
                paint_label(&words, style.font_size, at, theme.faint, window);
            }
        }
        let (top, bottom) = (view.top, view.top + view.height());
        let ink_took = std::cell::Cell::new(Duration::ZERO);
        let text_took = std::cell::Cell::new(Duration::ZERO);
        let mut images_took: Option<Duration> = None;
        for page in self.pages_in(view) {
            let sheet = view.rect(paper.sheet(page));
            if !flow {
                window.paint_quad(fill(sheet.dilate(px(1.)), theme.sheet_border));
                window.paint_quad(fill(sheet, theme.surface));
            }
            let from = self.pieces.partition_point(|piece| piece.page < page);
            let to = self.pieces.partition_point(|piece| piece.page <= page);
            let mut pieces: Vec<&Piece> = self.pieces[from..to]
                .iter()
                .filter(|piece| {
                    let pad = self.blocks[piece.block].style().pad;
                    self.settled_block(piece.block)
                        && !self.spare(piece)
                        && piece.origin.y + self.piece_height(piece) + pad >= top
                        && piece.origin.y - pad <= bottom
                })
                .collect();
            let headers: Vec<Piece> = pieces
                .iter()
                .filter_map(|piece| self.header_again(piece))
                .collect();
            pieces.extend(headers.iter());
            window.with_content_mask(Some(ContentMask { bounds: sheet }), |window| {
                {
                    let _took = TookInto(&text_took, Instant::now());
                    let took =
                        self.paint_sheet(&pieces, view, overlay, Text::Glyphs, theme, window);
                    images_took = add(images_took, took);
                }
                let _took = TookInto(&ink_took, Instant::now());
                // One path for each run of strokes of one colour, in order,
                // so GPUI takes one path where it took hundreds. Each run's
                // vertices are counted first, so its buffer is made once at
                // its size instead of growing by doubling.
                let shown: Vec<(&PlacedInk, &Path<Pixels>)> = ink
                    .iter()
                    .filter(|ink| ink.on == InkOn::Sheet(page))
                    .filter_map(|ink| match &ink.mark {
                        InkMark::Path(path) => Some((ink, &**path)),
                        InkMark::Dot(_) => None,
                    })
                    .filter(|(ink, path)| {
                        let y = ink.origin.0.y;
                        y + path.bounds.bottom() >= top && y + path.bounds.top() <= bottom
                    })
                    .collect();
                for run in shown.chunk_by(|a, b| a.0.color == b.0.color) {
                    let (first, path) = run[0];
                    let mut joined = view.path_with_room(
                        first.origin.0,
                        path,
                        run.iter().map(|(_, path)| path.vertices.len()).sum(),
                    );
                    for (ink, path) in &run[1..] {
                        view.extend_path(&mut joined, ink.origin.0, path);
                    }
                    window.paint_path(joined, first.color);
                }
            });
        }
        self.paint_caret(view, overlay, theme, window);
        Some((ink_took.get(), text_took.get(), images_took))
    }

    /// Every box in view and everything drawn on the bare canvas in one
    /// paint order, a newer one over an older one of any kind, so a box made
    /// after a shape paints over it. Ink on a box's text moves with the box
    /// but paints at its own place in that order, as bare ink does. Frames
    /// paint first, under everything. A box with no background shows what
    /// lies under it, one with a background paints it under its text, and
    /// an image box paints its image at every zoom. The outlines and handles of picked and
    /// hovered boxes go over everything, so nothing hides what is picked.
    /// The viewport is the only edge.
    fn paint_canvas(
        &self,
        view: &ViewMap,
        overlay: &Overlay,
        ink: &[PlacedInk],
        theme: &Theme,
        window: &mut Window,
    ) -> (Duration, Duration, Option<Duration>) {
        if !overlay.bare {
            window.paint_quad(fill(view.viewport, theme.surface));
            if let Some(grid) = overlay.grid {
                paint_grid(grid, view, theme, window);
            }
        }
        let mut images_took: Option<Duration> = None;
        let text = Text::on_canvas(view);
        let boxes = self.boxes();
        let mut shown = vec![false; boxes.len()];
        for ix in self.boxes_in(view) {
            shown[ix] = true;
        }
        // All ink, the bare canvas's and that on a box's text alike, takes
        // its own place in the one paint order it shares with the boxes,
        // so a stroke drawn over a box paints over it and the layer
        // commands move it as they move a box. Already in order as the
        // editor gives it; a stable sort keeps the marks of one stroke or
        // shape together.
        let mut bare: Vec<&PlacedInk> = ink.iter().collect();
        bare.sort_by_key(|ink| ink.seq);
        let mut order: Vec<usize> = (0..boxes.len()).filter(|&ix| shown[ix]).collect();
        order.sort_by_key(|&ix| boxes[ix].seq);
        // A layer of dots is one scene layer, so GPUI orders it once instead
        // of once per dot. Paths take their own draw orders: GPUI copies the
        // paths of one draw order rectangle by rectangle, which counts a
        // pixel twice where their bounds overlap, and one order for
        // overlapping paths would darken their edges.
        let ink_took = std::cell::Cell::new(Duration::ZERO);
        let text_took = std::cell::Cell::new(Duration::ZERO);
        let paint_ink = |layer: &[&PlacedInk], window: &mut Window| {
            let started = Instant::now();
            let _took = TookInto(&ink_took, started);
            let marks = layer_marks(view, layer);
            if !marks.iter().all(|(mark, _)| matches!(mark, Mark::Dot(_))) {
                for (mark, color) in marks {
                    if let Mark::Path(path) = mark {
                        window.paint_path(path, color);
                    }
                }
                return;
            }
            let Some(bounds) = marks
                .iter()
                .map(|(mark, _)| match mark {
                    Mark::Path(path) => path.bounds,
                    Mark::Dot(rect) => *rect,
                })
                .reduce(|all, b| all.union(&b))
            else {
                return;
            };
            window.paint_layer(bounds, |window| {
                for (mark, color) in marks {
                    match mark {
                        Mark::Path(path) => window.paint_path(path, color),
                        Mark::Dot(rect) => {
                            let radius = rect.size.width / 2.;
                            window.paint_quad(fill(rect, color).corner_radii(radius));
                        }
                    }
                }
            });
        };
        window.with_content_mask(
            Some(ContentMask {
                bounds: view.viewport,
            }),
            |window| {
                paint_frames(view, &overlay.frames, text, window);
                let mut painted = 0;
                for &ix in &order {
                    let under =
                        painted + bare[painted..].partition_point(|ink| ink.seq < boxes[ix].seq);
                    paint_ink(&bare[painted..under], window);
                    painted = under;
                    if shown[ix] && boxes[ix].card() {
                        let outline = boxes[ix].outline();
                        let rect = view.rect(outline);
                        let radius = CARD_RADIUS * view.zoom;
                        // The design's soft shadow under the paper, near
                        // in: zoomed out it shows little and slows a frame
                        // full of boxes.
                        let (paper, _) = box_paper(boxes[ix].lone_card, theme);
                        if view.zoom >= SHADOW_ZOOM && text == Text::Glyphs {
                            let lifted = overlay.marks.hovered == Some(boxes[ix].id);
                            window.paint_drop_shadows(
                                rect,
                                gpui::Corners::all(radius),
                                &box_shadows(view.zoom, lifted, theme),
                            );
                        }
                        window.paint_quad(fill(rect, paper).corner_radii(radius));
                        if let Some(tint) =
                            card_tint(boxes[ix].border, boxes[ix].fill, outline, theme)
                        {
                            window.paint_quad(fill(rect, tint).corner_radii(radius));
                        }
                    } else if shown[ix]
                        && view.zoom >= SHADOW_ZOOM
                        && text == Text::Glyphs
                        && boxes[ix].lone_card
                        && self.pieces[boxes[ix].blocks.clone()]
                            .iter()
                            .any(|piece| self.face_piece(piece).is_some())
                    {
                        // A card alone in a box lifts off the board as the
                        // other boxes do; its face paints its own paper.
                        let lifted = overlay.marks.hovered == Some(boxes[ix].id);
                        window.paint_drop_shadows(
                            view.rect(boxes[ix].outline()),
                            gpui::Corners::all(CARD_RADIUS * view.zoom),
                            &box_shadows(view.zoom, lifted, theme),
                        );
                    } else if shown[ix]
                        && let Some(background) = boxes[ix].fill
                    {
                        let outline = boxes[ix].outline();
                        let background = box_background(background, outline, theme);
                        window
                            .paint_quad(fill(view.rect(outline), background).corner_radii(px(3.)));
                    }
                    if shown[ix] {
                        let _took = TookInto(&text_took, Instant::now());
                        let pieces: Vec<&Piece> = self.pieces[boxes[ix].blocks.clone()]
                            .iter()
                            .filter(|piece| self.settled_block(piece.block) && !self.spare(piece))
                            .collect();
                        let took = self.paint_sheet(&pieces, view, overlay, text, theme, window);
                        images_took = add(images_took, took);
                        if let Some(card) = overlay.cards.get(&ix) {
                            self.paint_card_shows(ix, card, view, text, theme, window);
                        }
                    }
                    let radius = boxes[ix].radius(view.zoom);
                    let rect = view.rect(boxes[ix].outline());
                    match (boxes[ix].border, boxes[ix].card() && shown[ix]) {
                        // A tinted card's line is its hue, softened, as in
                        // the design; a plain box's border is as picked.
                        (Some(tint), true) => paint_border(
                            rect,
                            radius,
                            theme.tint(tint).opacity(CARD_LINE_ALPHA),
                            window,
                        ),
                        (Some(tint), false) => paint_border(rect, radius, theme.tint(tint), window),
                        (None, true) => {
                            let (_, edge) = box_paper(boxes[ix].lone_card, theme);
                            paint_border(rect, radius, edge, window)
                        }
                        (None, false) => {}
                    }
                }
                paint_ink(&bare[painted..], window);
                for ix in order {
                    let (id, touch) = (boxes[ix].id, boxes[ix].touch());
                    let outline = view.rect(boxes[ix].outline());
                    let radius = boxes[ix].radius(view.zoom);
                    let marks = &overlay.marks;
                    // A card box's remove button and its resize corner, as
                    // in the design.
                    let dressed = shown[ix] && boxes[ix].card() && !boxes[ix].lone_card;
                    let awake = marks.hovered == Some(id)
                        || marks.editing == Some(id)
                        || marks.picked.contains(&id);
                    if dressed && awake && text != Text::Bars {
                        let lit = marks.remove_lit == Some(id);
                        paint_box_remove(boxes[ix].outline(), view, lit, theme, window);
                    }
                    if marks.editing == Some(id) && boxes[ix].card() {
                        paint_focus_ring(outline, radius, theme, window);
                    }
                    if dressed
                        && (marks.hovered == Some(id) || marks.editing == Some(id))
                        && !marks.handles.contains(&id)
                    {
                        paint_size_corner(outline, theme, window);
                    }
                    if overlay.marks.outlined.contains(&id) && !(dressed && awake) {
                        paint_border(outline, radius, theme.muted.opacity(0.45), window);
                    }
                    if overlay.marks.picked.contains(&id) {
                        paint_outline(outline, radius, theme, window);
                    }
                    if matches!(overlay.marks.target, Some((target, _)) if target == id) {
                        paint_outline(outline, radius, theme, window);
                    }
                    if overlay.marks.connectors.contains(&id) {
                        let lit = overlay
                            .marks
                            .target
                            .and_then(|(target, side)| side.filter(|_| target == id));
                        paint_connectors(view.rect(touch), lit, theme, window);
                    }
                    if overlay.marks.handles.contains(&id) {
                        paint_box_handles(outline, boxes[ix].image, theme, window);
                    }
                }
                for (spots, lit) in &overlay.marks.shape_handles {
                    for (side, spot) in spots {
                        paint_connector(*spot, *lit == Some(*side), theme, window);
                    }
                }
                paint_line_labels(view, &overlay.lines, text, theme, window);
                if let Some(preview) = &overlay.preview {
                    window.paint_path(view.path(Point::default(), &preview.path), theme.accent);
                }
                self.paint_caret(view, overlay, theme, window);
                self.paint_marks(view, &overlay.marks, theme, window);
            },
        );
        (ink_took.get(), text_took.get(), images_took)
    }

    /// What note card or link card `ix` shows besides its own text: a note
    /// card's title on its first row, the muted line under the title, and
    /// a page's first blocks under that, read-only, fading out at the
    /// box's foot.
    fn paint_card_shows(
        &self,
        ix: usize,
        card: &CardPaint,
        view: &ViewMap,
        text: Text,
        theme: &Theme,
        window: &mut Window,
    ) {
        let column = &self.boxes()[ix];
        let Some(piece) = self.pieces.get(column.blocks.start) else {
            return;
        };
        let style = *self.blocks[piece.block].style();
        let (left, width) = (column.bounds.left(), column.bounds.size.width);
        let place = |y: Pixels, line_height: Pixels| Place {
            origin: view.point(point(left, y)),
            line_height,
            zoom: view.zoom,
            text_zoom: view.text_zoom,
        };
        let glyphs = text == Text::Glyphs;
        if !card.title.is_empty() && glyphs {
            let color = match card.look {
                CardLook::Live => theme.text,
                CardLook::Muted | CardLook::Gone => theme.muted,
            };
            let shaped = fitted_line(&card.title, style.font_size, style.weight, width, window);
            let at = place(piece.origin.y, style.line_height);
            paint_label(&shaped, style.font_size, at, color, window);
            if card.look == CardLook::Gone {
                let middle = piece.origin.y + style.line_height / 2.;
                let strike =
                    view.rect(Bounds::new(point(left, middle), size(shaped.width, px(0.))));
                let strike = Bounds::new(strike.origin, size(strike.size.width, px(1.)));
                window.paint_quad(fill(strike, theme.muted));
            }
        }
        let mut y = piece.origin.y + style.line_height * piece.rows.len().max(1) as f32;
        if let Some(below) = &card.below {
            if glyphs {
                let size = CARD_BELOW_SIZE * style.scale;
                let shaped = fitted_line(below, size, gpui::FontWeight::NORMAL, width, window);
                paint_label(&shaped, size, place(y, style.below), theme.muted, window);
            }
            y += style.below;
        }
        let Some(preview) = &card.preview else {
            return;
        };
        let area = Bounds::from_corners(
            point(left, y + px(2.) * style.scale),
            point(left + width, column.bounds.bottom()),
        );
        if area.size.height <= px(0.) {
            return;
        }
        let screen = view.rect(area);
        let inside = ViewMap {
            viewport: screen,
            zoom: view.zoom,
            text_zoom: view.text_zoom,
            across: Across::Left(px(0.)),
            top: px(0.),
        };
        let quiet = Theme {
            text: theme.muted,
            ..*theme
        };
        window.with_content_mask(Some(ContentMask { bounds: screen }), |window| {
            let pieces: Vec<&Piece> = preview
                .pieces
                .iter()
                .filter(|piece| piece.origin.y < area.size.height)
                .collect();
            preview.paint_sheet(&pieces, &inside, &Overlay::default(), text, &quiet, window);
        });
        // The preview fades into the card at its foot, the card's tint
        // over the fade as over the rest of it.
        let fade = Bounds::from_corners(
            point(left, (column.bounds.bottom() - CARD_FADE).max(area.top())),
            point(left + width, column.bounds.bottom() + px(1.)),
        );
        let fade = view.rect(fade);
        window.paint_quad(fill(
            fade,
            gpui::linear_gradient(
                180.,
                gpui::linear_color_stop(theme.card.opacity(0.), 0.),
                gpui::linear_color_stop(theme.card, 1.),
            ),
        ));
        if let Some(tint) = card_tint(column.border, column.fill, column.outline(), theme) {
            window.paint_quad(fill(fade, tint));
        }
    }

    /// The box around a selection, the marquee, and a pending click's
    /// caret, where the first row of the box it starts will be.
    fn paint_marks(&self, view: &ViewMap, marks: &CanvasMarks, theme: &Theme, window: &mut Window) {
        if let Some(group) = marks.group {
            paint_dashed(view.rect(group.0), theme, window);
        }
        if let Some(marquee) = marks.marquee {
            paint_dashed(view.rect(marquee.0), theme, window);
        }
        if let Some(at) = marks.pending {
            let height = BlockStyle::of(BlockKind::Paragraph).line_height;
            let mut caret = view.rect(Bounds::new(
                point(at.0.x, at.0.y - height / 2.),
                size(CARET_WIDTH, height),
            ));
            caret.size.width = CARET_WIDTH;
            window.paint_quad(fill(caret, theme.accent));
        }
    }

    fn paint_caret(&self, view: &ViewMap, overlay: &Overlay, theme: &Theme, window: &mut Window) {
        if let Some((at, _)) = overlay.caret
            && self.settled_block(at.block)
            && let Some(image) = self.image_bounds(at)
        {
            paint_pick(view.rect(image), theme, window);
            return;
        }
        // The caret on a face is its pick, and no caret shows in it.
        if let Some((at, _)) = overlay.caret
            && let Some(face) = self
                .pieces_of(at.block)
                .next()
                .and_then(|piece| self.face_piece(piece))
        {
            if self.settled_block(at.block) {
                paint_outline(view.rect(face.frame), px(3.), theme, window);
            }
            return;
        }
        if let Some((at, affinity)) = overlay.caret
            && self.settled_block(at.block)
            && let Some(caret) = self.caret_bounds(at, affinity)
        {
            if overlay.block_caret {
                let block = Bounds::new(
                    caret.origin,
                    size(caret.size.height * BLOCK_CARET, caret.size.height),
                );
                window.paint_quad(fill(view.rect(block), theme.accent.opacity(0.45)));
                return;
            }
            let mut caret = view.rect(caret);
            caret.size.width = CARET_WIDTH;
            window.paint_quad(fill(caret, theme.accent));
        }
    }

    /// Paints `pieces`, and returns how long their images took when any
    /// showed. Images paint after the panels and before the selection, so
    /// the selection and the ink land over them.
    fn paint_sheet(
        &self,
        pieces: &[&Piece],
        view: &ViewMap,
        overlay: &Overlay,
        text: Text,
        theme: &Theme,
        window: &mut Window,
    ) -> Option<Duration> {
        let radius = PANEL_RADIUS * view.zoom;
        let turning = |piece: &Piece| {
            overlay
                .flip
                .filter(|(block, _)| *block == piece.block)
                .map(|(_, done)| done)
        };
        let edge = |block: usize| card_edge(overlay.card_colors.get(&block).copied(), theme);
        for piece in pieces {
            if let Some(grid) = self.table_grid(piece) {
                paint_table_grid(&grid, view, theme, window);
                continue;
            }
            if let Some(face) = self.face_piece(piece) {
                let style = self.blocks[piece.block].style();
                let done = turning(piece);
                let edge = edge(piece.block);
                let picked = overlay
                    .caret
                    .is_some_and(|(spot, _)| spot.block == piece.block);
                let on_canvas = matches!(self.ground, Ground::Canvas(_));
                card_face::paint_face(
                    &face, style, edge, text, done, picked, on_canvas, view, theme, window,
                );
                if overlay.suspended.contains(&piece.block) && face.top && text == Text::Glyphs {
                    paint_suspended(&face, style, view, theme, window);
                }
            } else if let Some(card) = self.card_piece(piece) {
                let style = self.blocks[piece.block].style();
                // On a canvas a card has no fill, as no box there has.
                let ground = match self.ground {
                    Ground::Sheets(_) => theme.card,
                    Ground::Canvas(_) => transparent_black(),
                };
                let edge = edge(piece.block);
                let layout = self.blocks[piece.block].layout();
                let focus = overlay
                    .caret
                    .filter(|(spot, _)| spot.block == piece.block)
                    .zip(layout)
                    .map(|((spot, affinity), layout)| {
                        let row = layout.row_of(spot.offset, affinity);
                        match layout.answer_first() {
                            Some(first) if row >= first => Part::Answer,
                            _ => Part::Question,
                        }
                    });
                match &card.dress {
                    Some(dress) => {
                        paint_dressed(&card, dress, style, focus, text, view, theme, window);
                    }
                    None => paint_card(&card, style, ground, edge, text, view, theme, window),
                }
            } else if let Some((bounds, first, last)) = self.panel(piece) {
                let round = |yes: bool| if yes { radius } else { px(0.) };
                let corners = Corners {
                    top_left: round(first),
                    top_right: round(first),
                    bottom_right: round(last),
                    bottom_left: round(last),
                };
                // A callout's band is its look's calm tint, open at a page
                // break as a code panel is.
                if let Some(callout) = overlay.callouts.get(&piece.block) {
                    let (band, _) = super::callout::colors(callout.look, theme);
                    window.paint_quad(fill(view.rect(bounds), band).corner_radii(corners));
                    continue;
                }
                let hairline = |yes: bool| if yes { px(1.) } else { px(0.) };
                window.paint_quad(
                    fill(view.rect(bounds), theme.code)
                        .corner_radii(corners)
                        .border_widths(Edges {
                            top: hairline(first),
                            right: px(1.),
                            bottom: hairline(last),
                            left: px(1.),
                        })
                        .border_color(theme.code_border),
                );
            }
        }
        let faces = self.face_images();
        for (block, bounds, hash) in faces {
            let shows = pieces.iter().any(|piece| piece.block == block)
                && turning_block(overlay, block)
                    .is_none_or(|done| card_face::text_shows(done) > 0.);
            if shows && text == Text::Glyphs {
                paint_face_image(bounds, overlay.face_images.get(&hash), view, theme, window);
            }
        }
        let mut images_took = None;
        for piece in pieces {
            let Some(image) = self.blocks[piece.block]
                .layout()
                .and_then(|layout| layout.image())
            else {
                continue;
            };
            let started = Instant::now();
            let rect = view.rect(Bounds::new(piece.origin, image.size));
            paint_image(rect, overlay.images.get(&piece.block), theme, window);
            images_took = add(images_took, Some(started.elapsed()));
        }
        for piece in pieces {
            self.paint_rows(piece, view, window, |row, layout, at, window| {
                let font_size = layout.style.font_size;
                painter::chips(layout.ink(row), font_size, at, theme.selected, window);
            });
        }
        if let (Some(tint), Ground::Sheets(sheets)) = (&overlay.tint, &self.ground) {
            // One rectangle per sheet, over the gaps between the blocks too.
            let mut tinted = pieces.iter().filter(|piece| tint.contains(&piece.block));
            if let Some(first) = tinted.next() {
                let last = tinted.next_back().unwrap_or(first);
                let rows = Bounds::from_corners(
                    point(first.origin.x - TINT_PAD, first.origin.y),
                    point(
                        first.origin.x + sheets.paper.text_width() + TINT_PAD,
                        last.origin.y + self.piece_height(last),
                    ),
                );
                window.paint_quad(fill(view.rect(rows), theme.selection).corner_radii(px(4.)));
            }
        }
        for piece in pieces {
            let from = overlay
                .found
                .partition_point(|(start, _)| start.block < piece.block);
            let found = overlay.found[from..]
                .iter()
                .take_while(|(start, _)| start.block == piece.block);
            for &(start, end) in found {
                for rect in self.selection_rects(piece, start, end) {
                    window.paint_quad(fill(view.rect(rect), theme.selection));
                }
            }
        }
        if let Some((start, end)) = overlay.selection {
            for piece in pieces {
                for rect in self.selection_rects(piece, start, end) {
                    window.paint_quad(fill(view.rect(rect), theme.selection));
                }
            }
        }
        if let Some((start, end)) = overlay.found_current {
            for piece in pieces {
                for rect in self.selection_rects(piece, start, end) {
                    window.paint_quad(fill(view.rect(rect), theme.accent.opacity(0.3)));
                }
            }
        }
        for piece in pieces {
            let Some(layout) = self.blocks[piece.block]
                .layout()
                .filter(|layout| layout.image().is_none())
            else {
                continue;
            };
            if overlay.dividers.contains(&piece.block) {
                self.paint_divider(piece, view, theme, window);
                continue;
            }
            if overlay.quotes.contains(&piece.block) {
                self.paint_quote_bar(piece, &overlay.quotes, view, theme, window);
            }
            if overlay.hover_line == Some(piece.block) && text == Text::Glyphs {
                self.paint_line_hover(piece, view, theme, window);
            }
            if let Some(callout) = overlay.callouts.get(&piece.block)
                && piece.rows.start == 0
                && text == Text::Glyphs
            {
                let writing = overlay.writing == Some(piece.block);
                self.paint_callout_title(piece, *callout, writing, view, theme, window);
            }
            let composing = overlay
                .composition
                .as_ref()
                .is_some_and(|(block, _)| *block == piece.block);
            if overlay.writing == Some(piece.block) && text == Text::Glyphs && !composing {
                self.paint_callout_hints(piece, view, theme, window);
            }
            if piece.rows.start == 0 {
                let pop = overlay.check_pops.get(&piece.block).copied();
                self.paint_marker(piece, view, text, pop, theme, window);
            }
            let composition = overlay
                .composition
                .as_ref()
                .filter(|(block, _)| *block == piece.block);
            // A quote's words in the second ink, as the design sets them.
            let plain = match overlay.quotes.contains(&piece.block) {
                true => theme.ink_2,
                false => theme.ink,
            };
            let color = if layout.muted() {
                theme.muted
            } else {
                self.text_tint(piece).map_or(plain, |tint| theme.tint(tint))
            };
            // A face turning over shows its new side once it is edge-on.
            let shows = turning(piece).map_or(1., card_face::text_shows);
            if shows <= 0. {
                continue;
            }
            let color = color.opacity(shows);
            if text == Text::Bars {
                self.paint_rows(piece, view, window, |row, layout, at, window| {
                    painter::bar(layout.ink(row), layout.style.font_size, at, color, window);
                });
                continue;
            }
            let links = overlay.links.get(&piece.block);
            let styled = overlay.styled.get(&piece.block);
            let colors: Vec<(Range<u32>, Hsla)> = match links {
                Some(links) => links
                    .iter()
                    .map(|(bytes, look)| (bytes.clone(), look.color(theme).opacity(shows)))
                    .collect(),
                None => overlay.code.get(&piece.block).map_or(vec![], |spans| {
                    spans
                        .iter()
                        .map(|span| (span.bytes.clone(), theme.token(span.token)))
                        .collect()
                }),
            };
            self.paint_rows(piece, view, window, |row, layout, at, window| {
                let bytes = &layout.rows()[row].bytes;
                // The row paints from its shift, which its caret stops hold.
                let shift = layout.shift(row);
                let underline = composition.and_then(|(_, range)| {
                    let lo = range.start.max(bytes.start);
                    let hi = range.end.min(bytes.end);
                    (lo < hi).then(|| layout.x_for(row, lo) - shift..layout.x_for(row, hi) - shift)
                });
                let x = |at: u32| layout.x_for(row, at) - shift;
                let on_row = |link: &Range<u32>| {
                    let lo = link.start.max(bytes.start);
                    let hi = link.end.min(bytes.end);
                    (lo < hi).then(|| x(lo)..x(hi))
                };
                let link_lines: Vec<(Range<Pixels>, Hsla)> = links
                    .into_iter()
                    .flatten()
                    .filter_map(|(link, look)| {
                        Some((on_row(link)?, look.color(theme).opacity(shows)))
                    })
                    .collect();
                let struck: Vec<Range<Pixels>> = links
                    .into_iter()
                    .flatten()
                    .filter(|(_, look)| *look == super::link::LinkLook::Gone)
                    .filter_map(|(link, _)| on_row(link))
                    .collect();
                let highlights: Vec<Range<Pixels>> = styled
                    .into_iter()
                    .flat_map(|styled| &styled.highlight)
                    .filter_map(on_row)
                    .collect();
                let strikes: Vec<Range<Pixels>> = styled
                    .into_iter()
                    .flat_map(|styled| &styled.strike)
                    .filter_map(on_row)
                    .collect();
                if !highlights.is_empty() {
                    let fill = crate::theme::highlight().opacity(shows);
                    let font_size = layout.style.font_size;
                    painter::highlight(layout.ink(row), font_size, at, &highlights, fill, window);
                }
                let ink = Ink {
                    text: color,
                    strike: theme.muted,
                    underline,
                    links: &link_lines,
                    struck: &struck,
                    strikes: &strikes,
                    colors: &colors,
                };
                painter::text(layout.ink(row), layout.style.font_size, at, &ink, window);
            });
        }
        images_took
    }

    /// Calls `paint` for each measured row of `piece` near the view, with
    /// the row's place on screen.
    fn paint_rows(
        &self,
        piece: &Piece,
        view: &ViewMap,
        window: &mut Window,
        mut paint: impl FnMut(usize, &BlockLayout, Place, &mut Window),
    ) {
        let Some(layout) = self.blocks[piece.block].layout() else {
            return;
        };
        let height = layout.line_height();
        let (top, bottom) = (view.top - height, view.top + view.height() + height);
        for row in piece.rows.clone() {
            let y = piece.origin.y + layout.row_offset(piece.rows.start, row);
            if y + height < top || y > bottom {
                continue;
            }
            let x = piece.origin.x + layout.style.inset + layout.shift(row);
            let at = Place {
                origin: view.point(point(x, y)),
                line_height: height,
                zoom: view.zoom,
                text_zoom: view.text_zoom,
            };
            paint(row, layout, at, window);
        }
    }

    /// The bar down a quote line's left, which runs on up through the gap
    /// to the quote line before it, so lines in a row show one bar.
    fn paint_quote_bar(
        &self,
        piece: &Piece,
        quotes: &std::collections::HashSet<usize>,
        view: &ViewMap,
        theme: &Theme,
        window: &mut Window,
    ) {
        let style = self.blocks[piece.block].style();
        let joined = piece.rows.start == 0
            && piece.block > 0
            && quotes.contains(&(piece.block - 1))
            && self
                .pieces_of(piece.block - 1)
                .last()
                .is_some_and(|before| {
                    before.page == piece.page
                        && (before.origin.y + self.piece_height(before) - piece.origin.y).abs()
                            <= style.before + px(0.5)
                });
        let up = if joined { style.before } else { px(0.) };
        let bounds = Bounds::new(
            point(piece.origin.x + px(4.) * style.scale, piece.origin.y - up),
            size(px(3.) * style.scale, self.piece_height(piece) + up),
        );
        let color = self
            .text_tint(piece)
            .map_or(theme.line_2, |tint| theme.tint(tint).opacity(0.5));
        window.paint_quad(fill(view.rect(bounds), color).corner_radii(px(1.5) * view.zoom));
    }

    /// A callout's icon in its look's colour, centred on its title's first
    /// row, and its type's own word, muted, while its title is empty and
    /// the caret is elsewhere, `writing` saying it is in the callout.
    fn paint_callout_title(
        &self,
        piece: &Piece,
        callout: flumen_model::Callout,
        writing: bool,
        view: &ViewMap,
        theme: &Theme,
        window: &mut Window,
    ) {
        let Some(layout) = self.blocks[piece.block].layout() else {
            return;
        };
        let style = &layout.style;
        let (_, ink) = super::callout::colors(callout.look, theme);
        let side = super::callout::ICON * style.scale;
        let top = piece.origin.y + (style.line_height - side) / 2.;
        let rect = view.rect(Bounds::new(
            point(piece.origin.x + super::callout::ICON_X * style.scale, top),
            size(side, side),
        ));
        let pen = super::icons::Pen::sized(f32::from(rect.size.width));
        super::icons::paint(super::callout::icon(callout), pen, ink, rect, window);
        if !writing && layout.rows()[0].bytes.is_empty() {
            let words = label(callout.default_title().into(), style.font_size, window);
            let at = Place {
                origin: view.point(point(piece.origin.x + style.inset, piece.origin.y)),
                line_height: style.line_height,
                zoom: view.zoom,
                text_zoom: view.text_zoom,
            };
            paint_label(&words, style.font_size, at, theme.muted, window);
        }
    }

    /// While the caret is in a callout: a faint Title on its empty title,
    /// and a faint Write here on its body while that is one empty line, on
    /// whichever of `piece`'s rows they fall.
    fn paint_callout_hints(
        &self,
        piece: &Piece,
        view: &ViewMap,
        theme: &Theme,
        window: &mut Window,
    ) {
        let Some(layout) = self.blocks[piece.block].layout() else {
            return;
        };
        let style = &layout.style;
        let rows = layout.rows();
        let title = rows
            .first()
            .is_some_and(|row| row.bytes.is_empty())
            .then_some(0);
        let body = rows
            .iter()
            .position(|row| row.line == 1)
            .filter(|&ix| rows[ix].bytes.is_empty() && rows.iter().all(|row| row.line <= 1));
        for (row, words) in [(title, tr("Title")), (body, tr("Write here"))] {
            let Some(row) = row.filter(|row| piece.rows.contains(row)) else {
                continue;
            };
            let y = piece.origin.y + layout.row_top(row) - layout.row_top(piece.rows.start);
            let words = label(words.into(), style.font_size, window);
            let at = Place {
                origin: view.point(point(piece.origin.x + style.inset, y)),
                line_height: style.line_height,
                zoom: view.zoom,
                text_zoom: view.text_zoom,
            };
            paint_label(&words, style.font_size, at, theme.faint, window);
        }
    }

    /// Each panel whose first row is in view, by block index: its band on
    /// that piece and the first row, so a callout's chevron sits on its
    /// title. The caller keeps the callouts.
    pub fn callout_titles(&self, view: &ViewMap) -> Vec<(usize, PageRect, PageRect)> {
        let pieces: Vec<&Piece> = match &self.ground {
            Ground::Sheets(_) => self.visible(view.top, view.top + view.height()).collect(),
            Ground::Canvas(columns) => self
                .boxes_in(view)
                .into_iter()
                .flat_map(|ix| &self.pieces[columns[ix].blocks.clone()])
                .collect(),
        };
        pieces
            .into_iter()
            .filter(|piece| piece.rows.start == 0 && self.settled_block(piece.block))
            .filter(|piece| {
                self.blocks[piece.block]
                    .layout()
                    .is_some_and(|layout| layout.card.is_none() && layout.face.is_none())
            })
            .filter_map(|piece| {
                let (band, _, _) = self.panel(piece)?;
                let line = self.blocks[piece.block].style().line_height;
                let width = band.size.width;
                let row = Bounds::new(piece.origin, size(width, line));
                Some((piece.block, PageRect(band), PageRect(row)))
            })
            .collect()
    }

    /// A table's header row over a piece of the table that a page break
    /// starts on a later sheet, in the room `place` left for it there. It
    /// is paint only: the note holds the header once, and a click there
    /// lands in the rows below.
    fn header_again(&self, piece: &Piece) -> Option<Piece> {
        let placed = &self.blocks[piece.block];
        let height = placed.repeated_header()?;
        let table = placed.layout()?.table()?;
        if table.cell(piece.rows.start).0 == 0 {
            return None;
        }
        Some(Piece {
            block: piece.block,
            page: piece.page,
            rows: table.bands[0].rows.clone(),
            origin: point(piece.origin.x, piece.origin.y - height),
        })
    }

    /// A table's grid on one piece: its rows' bands there, its columns'
    /// edges, and whether the first band is its header. `None` for a block
    /// that isn't a measured table.
    fn table_grid(&self, piece: &Piece) -> Option<TableGrid> {
        let layout = self.blocks[piece.block].layout()?;
        let table = layout.table()?;
        let last = piece.rows.end.max(piece.rows.start + 1) - 1;
        let (first_band, last_band) = (table.cell(piece.rows.start).0, table.cell(last).0);
        let left = piece.origin.x + layout.style.inset;
        let top = piece.origin.y - table.bands[first_band].top;
        let bands = (first_band..=last_band)
            .map(|band| {
                let band = &table.bands[band];
                Bounds::new(
                    point(left, top + band.top),
                    size(table.width(), band.height),
                )
            })
            .collect();
        Some(TableGrid {
            bands,
            cols: table.cols.iter().map(|(x, _)| left + *x).skip(1).collect(),
            header: table.header && first_band == 0,
        })
    }

    /// The measured tables with a piece in `within`, page units, for the
    /// handles a table shows: each column's edges and each row's band.
    pub(super) fn table_shapes(&self, within: Bounds<Pixels>) -> Vec<TableShape> {
        let mut shapes: Vec<TableShape> = vec![];
        for piece in &self.pieces {
            let Some(layout) = self.blocks[piece.block].layout() else {
                continue;
            };
            let Some(table) = layout.table() else {
                continue;
            };
            let last = piece.rows.end.max(piece.rows.start + 1) - 1;
            let (first_band, last_band) = (table.cell(piece.rows.start).0, table.cell(last).0);
            let left = piece.origin.x + layout.style.inset;
            let top = piece.origin.y - table.bands[first_band].top;
            let rows: Vec<(usize, Bounds<Pixels>)> = (first_band..=last_band)
                .map(|band| {
                    let at = &table.bands[band];
                    let rect =
                        Bounds::new(point(left, top + at.top), size(table.width(), at.height));
                    (band, rect)
                })
                .collect();
            let (Some((_, first)), Some((_, end))) = (rows.first(), rows.last()) else {
                continue;
            };
            let outline = Bounds::from_corners(first.origin, end.bottom_right());
            if !outline.intersects(&within) {
                continue;
            }
            match shapes.last_mut().filter(|shape| shape.block == piece.block) {
                Some(shape) => {
                    shape.rows.extend(rows);
                    shape.pieces.push(outline);
                }
                None => shapes.push(TableShape {
                    block: piece.block,
                    cols: table
                        .cols
                        .iter()
                        .map(|(x, width)| (left + *x, left + *x + *width))
                        .collect(),
                    rows,
                    row_count: table.bands.len(),
                    pieces: vec![outline],
                    below: None,
                    gutter: match &self.ground {
                        Ground::Sheets(_) => None,
                        Ground::Canvas(columns) => columns
                            .get(piece.page)
                            .map(|column| left - column.outline().left()),
                    },
                }),
            }
        }
        // What starts right under each table: the next block's first line,
        // when it is on the same sheet or in the same box.
        for shape in &mut shapes {
            let Some(last) = self
                .pieces
                .iter()
                .rposition(|piece| piece.block == shape.block)
            else {
                continue;
            };
            shape.below = self
                .pieces
                .get(last + 1)
                .filter(|next| next.block == shape.block + 1 && next.page == self.pieces[last].page)
                .map(|next| next.origin.y);
        }
        shapes
    }

    /// A divider's line: one window pixel in the border colour across its
    /// column, halfway down its row.
    /// The hover fill behind a checklist line under the pointer: the
    /// column's width and a little past it, with the rows' 6 px corner.
    fn paint_line_hover(&self, piece: &Piece, view: &ViewMap, theme: &Theme, window: &mut Window) {
        let width = match &self.ground {
            Ground::Sheets(sheets) => sheets.paper.text_width(),
            Ground::Canvas(columns) => columns[piece.page].bounds.size.width,
        };
        let out = px(6.);
        let rect = view.rect(Bounds::new(
            point(piece.origin.x - out, piece.origin.y),
            size(width + out * 2., self.piece_height(piece)),
        ));
        window.paint_quad(fill(rect, theme.hover).corner_radii(px(crate::ui::R2) * view.zoom));
    }

    fn paint_divider(&self, piece: &Piece, view: &ViewMap, theme: &Theme, window: &mut Window) {
        let width = match &self.ground {
            Ground::Sheets(sheets) => sheets.paper.text_width(),
            Ground::Canvas(columns) => columns[piece.page].bounds.size.width,
        };
        let middle = piece.origin.y + self.piece_height(piece) / 2.;
        let rect = view.rect(Bounds::new(
            point(piece.origin.x, middle),
            size(width, px(0.)),
        ));
        let line = Bounds::new(
            point(rect.origin.x, rect.origin.y.floor()),
            size(rect.size.width, px(1.)),
        );
        let color = self
            .text_tint(piece)
            .map_or(theme.border, |tint| theme.tint(tint).opacity(0.5));
        window.paint_quad(fill(line, color));
    }

    fn paint_marker(
        &self,
        piece: &Piece,
        view: &ViewMap,
        text: Text,
        check_pop: Option<f32>,
        theme: &Theme,
        window: &mut Window,
    ) {
        let placed = &self.blocks[piece.block];
        let style = placed.style();
        let height = style.line_height;
        let at = piece.origin;
        match placed.marker {
            Marker::None => {}
            Marker::Bullet(depth) => {
                let dot = px(6.) * style.scale;
                let bounds = Bounds::new(
                    point(
                        at.x + style.indent + px(10.) * style.scale,
                        at.y + (height - dot) / 2.,
                    ),
                    size(dot, dot),
                );
                let color = self
                    .text_tint(piece)
                    .map_or(theme.text, |tint| theme.tint(tint));
                let rect = view.rect(bounds);
                let round = dot / 2. * view.zoom;
                window.paint_quad(match bullet(depth) {
                    Bullet::Disc => fill(rect, color).corner_radii(round),
                    Bullet::Circle => fill(rect, gpui::transparent_black())
                        .corner_radii(round)
                        .border_widths(px(1.25) * style.scale * view.zoom)
                        .border_color(color),
                    Bullet::Square => fill(rect, color),
                });
            }
            Marker::Number(n, depth) => {
                let line = label(
                    Marker::number_label(n, depth).into(),
                    style.font_size,
                    window,
                );
                let x = at.x + style.inset - px(6.) * style.scale - line.width;
                let place = Place {
                    origin: view.point(point(x, at.y)),
                    line_height: height,
                    zoom: view.zoom,
                    text_zoom: view.text_zoom,
                };
                match text {
                    Text::Glyphs => paint_label(&line, style.font_size, place, theme.muted, window),
                    Text::Bars => {
                        let ink = label_ink(&line, height);
                        painter::bar(&ink, style.font_size, place, theme.muted, window);
                    }
                }
            }
            Marker::Check { done } => {
                let Some(bounds) = self.checkbox(piece.block) else {
                    return;
                };
                let screen = view.rect(bounds);
                let radius = px(crate::ui::R1) * style.scale * view.zoom;
                if done {
                    let (box_rect, fill_alpha, tick_alpha) = match check_pop {
                        Some(t) => {
                            let scale = motion::check_pop_scale(t);
                            let w = screen.size.width * scale;
                            let h = screen.size.height * scale;
                            let center = screen.center();
                            let scaled = Bounds::new(
                                point(center.x - w / 2., center.y - h / 2.),
                                size(w, h),
                            );
                            let fill_a = motion::ease_out_cubic(t);
                            let tick_a = ((t - 0.15) / 0.85).clamp(0., 1.);
                            (scaled, fill_a, tick_a)
                        }
                        None => (screen, 1., 1.),
                    };
                    if fill_alpha < 1. {
                        window.paint_quad(
                            fill(screen, gpui::transparent_black())
                                .corner_radii(radius)
                                .border_widths(px(1.5) * style.scale * view.zoom)
                                .border_color(theme.ink_4.opacity(1. - fill_alpha)),
                        );
                    }
                    window.paint_quad(
                        fill(box_rect, theme.accent.opacity(fill_alpha)).corner_radii(radius),
                    );
                    if text == Text::Bars || tick_alpha <= 0. {
                        return;
                    }
                    // The design's check, 11 of the box's 16, in a heavy stroke.
                    let tick = screen.size.width * (11. / 16.);
                    let centre = screen.center();
                    let tick_box = Bounds::new(
                        point(centre.x - tick / 2., centre.y - tick / 2.),
                        size(tick, tick),
                    );
                    super::icons::paint(
                        super::icons::menu::CHECK,
                        super::icons::Pen {
                            size: 11.,
                            weight: 2.6,
                            dash: None,
                        },
                        theme.on_accent.opacity(tick_alpha),
                        tick_box,
                        window,
                    );
                } else {
                    window.paint_quad(
                        fill(screen, gpui::transparent_black())
                            .corner_radii(radius)
                            .border_widths(px(1.5) * style.scale * view.zoom)
                            .border_color(theme.ink_4),
                    );
                }
            }
        }
    }
}

/// The character of `row` nearest `centre` across. A wrapping row's end is
/// the next row's first character, which would put the origin on the next
/// row, maybe on the next sheet, so it never counts.
fn nearest_character((piece, layout, row, line): SheetRow<'_>, centre: Point<Pixels>) -> InkSpot {
    let bytes = &layout.rows()[row].bytes;
    let wraps = layout
        .rows()
        .get(row + 1)
        .is_some_and(|next| next.line == layout.rows()[row].line);
    let x = centre.x - line.left();
    let offset = layout.rows()[row]
        .stops
        .iter()
        .filter(|(byte, _)| !wraps || *byte < bytes.end)
        .min_by(|(_, a), (_, b)| f32::from((*a - x).abs()).total_cmp(&f32::from((*b - x).abs())))
        .map_or(bytes.start, |(byte, _)| *byte);
    InkSpot::Text(Spot {
        block: piece.block,
        offset,
    })
}

/// How a bullet looks at each depth: a disc, a circle, a square, and a
/// circle again.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Bullet {
    Disc,
    Circle,
    Square,
}

pub(super) fn bullet(depth: u8) -> Bullet {
    match depth {
        0 => Bullet::Disc,
        2 => Bullet::Square,
        _ => Bullet::Circle,
    }
}

pub(super) fn paint_label(
    line: &ShapedLine,
    font_size: Pixels,
    at: Place,
    color: Hsla,
    window: &mut Window,
) {
    let ink = Ink {
        text: color,
        strike: color,
        underline: None,
        links: &[],
        struck: &[],
        strikes: &[],
        colors: &[],
    };
    painter::text(
        &label_ink(line, at.line_height),
        font_size,
        at,
        &ink,
        window,
    );
}

/// A page card's editable form, as the design's: a paper card with an
/// accent border and a tinted ring round it, the strip of its face across
/// its top, a labelled field round each part, the one the caret is in with
/// an accent border, and a tinted Done button under the answer.
#[expect(clippy::too_many_arguments, reason = "what one card paints with")]
fn paint_dressed(
    card: &CardPiece,
    dress: &Dressed,
    style: &BlockStyle,
    focus: Option<Part>,
    text: Text,
    view: &ViewMap,
    theme: &Theme,
    window: &mut Window,
) {
    let radius = card_face::PAGE_CARD_RADIUS * view.zoom;
    let round = |yes: bool| if yes { radius } else { px(0.) };
    let corners = |extra: Pixels| Corners {
        top_left: if card.top { radius + extra } else { px(0.) },
        top_right: if card.top { radius + extra } else { px(0.) },
        bottom_right: if card.bottom { radius + extra } else { px(0.) },
        bottom_left: if card.bottom { radius + extra } else { px(0.) },
    };
    let tint = card_face::page_tint(theme);
    let frame = view.rect(card.frame);
    let ring = px(2.);
    let grow = |yes: bool| if yes { ring } else { px(0.) };
    let outer = Bounds::from_corners(
        point(frame.left() - ring, frame.top() - grow(card.top)),
        point(frame.right() + ring, frame.bottom() + grow(card.bottom)),
    );
    window.paint_quad(fill(outer, tint).corner_radii(corners(ring)));
    let line = px(1.);
    let edge = |yes: bool| if yes { line } else { px(0.) };
    window.paint_quad(
        fill(frame, theme.background)
            .corner_radii(Corners {
                top_left: round(card.top),
                top_right: round(card.top),
                bottom_right: round(card.bottom),
                bottom_left: round(card.bottom),
            })
            .border_widths(Edges {
                top: edge(card.top),
                right: line,
                bottom: edge(card.bottom),
                left: line,
            })
            .border_color(theme.accent),
    );
    if let Some((strip, close)) = dress.strip {
        card_face::paint_page_strip(strip, Some(close), text, view, theme, window);
    }
    let field_radius = px(6.) * view.zoom;
    for field in &dress.fields {
        let border = match focus == Some(field.part) {
            true => theme.accent,
            false => theme.border,
        };
        window.paint_quad(
            fill(view.rect(field.bounds), theme.background)
                .corner_radii(field_radius)
                .border_widths(line)
                .border_color(border),
        );
    }
    let done_radius = px(7.) * view.zoom;
    if let Some(done) = dress.done {
        window.paint_quad(fill(view.rect(done), tint).corner_radii(done_radius));
    }
    if text == Text::Bars {
        return;
    }
    let place = |x: Pixels, y: Pixels, line_height: Pixels| Place {
        origin: view.point(point(x, y)),
        line_height,
        zoom: view.zoom,
        text_zoom: view.text_zoom,
    };
    let label_size = px(11.) * style.scale;
    for field in &dress.fields {
        let name = label(field.part.placeholder().into(), label_size, window);
        let at = place(
            field.bounds.left(),
            field.bounds.top() - FIELD_LABEL_ABOVE * style.scale,
            FIELD_LABEL_LINE * style.scale,
        );
        paint_label(&name, label_size, at, theme.muted, window);
        if field.blank {
            let words = label(field.part.prompt().into(), style.font_size, window);
            let at = place(
                card.frame.left() + style.inset,
                field.bounds.top() + px(1.) * style.scale,
                style.line_height,
            );
            paint_label(&words, style.font_size, at, theme.muted, window);
        }
    }
    if let Some(done) = dress.done {
        let icon = px(14.) * style.scale;
        let pad = px(9.) * style.scale;
        let at = view.rect(Bounds::new(
            point(done.left() + pad, done.center().y - icon / 2.),
            size(icon, icon),
        ));
        let pen = super::icons::Pen::sized(f32::from(at.size.width));
        super::icons::paint(super::icons::menu::CHECK, pen, theme.accent, at, window);
        let words_size = px(12.) * style.scale;
        let words = label(tr(DONE).into(), words_size, window);
        let at = place(
            done.left() + pad + icon + px(6.) * style.scale,
            done.top(),
            done.size.height,
        );
        paint_label(&words, words_size, at, theme.accent, window);
    }
}

/// The word on a page card's Done button, which stops writing in it.
pub const DONE: &str = tx("Done");

/// A card's frame, open where a page break cuts it, its divider, and in
/// the left inset a muted letter on each part's first row, with the muted
/// name of a part that is empty. The border and the divider are one screen
/// pixel at any zoom.
#[expect(clippy::too_many_arguments, reason = "what one card paints with")]
fn paint_card(
    card: &CardPiece,
    style: &BlockStyle,
    ground: Hsla,
    strip: Hsla,
    text: Text,
    view: &ViewMap,
    theme: &Theme,
    window: &mut Window,
) {
    let radius = PANEL_RADIUS * view.zoom;
    let round = |yes: bool| if yes { radius } else { px(0.) };
    let line = px(1.);
    let edge = |yes: bool| if yes { line } else { px(0.) };
    window.paint_quad(
        fill(view.rect(card.frame), ground)
            .corner_radii(Corners {
                top_left: round(card.top),
                top_right: round(card.top),
                bottom_right: round(card.bottom),
                bottom_left: round(card.bottom),
            })
            .border_widths(Edges {
                top: edge(card.top),
                right: line,
                bottom: edge(card.bottom),
                left: line,
            })
            .border_color(theme.border),
    );
    paint_card_edge(card.frame, card.top, card.bottom, strip, view, window);
    let left = card.frame.left() + style.inset;
    let right = card.frame.right() - style.right;
    if let Some(y) = card.divider() {
        let mut rule = view.rect(Bounds::from_corners(point(left, y), point(right, y)));
        rule.origin.y -= line / 2.;
        rule.size.height = line;
        window.paint_quad(fill(rule, theme.border));
    }
    if text == Text::Bars {
        return;
    }
    let place = |x: Pixels, y: Pixels| Place {
        origin: view.point(point(x, y)),
        line_height: style.line_height,
        zoom: view.zoom,
        text_zoom: view.text_zoom,
    };
    let muted = Ink {
        text: theme.muted,
        strike: theme.muted,
        underline: None,
        links: &[],
        struck: &[],
        strikes: &[],
        colors: &[],
    };
    let letter_size = card_letter_size(style);
    for row in &card.parts {
        let letter = label(row.part.letter().into(), letter_size, window);
        let at = place(card.frame.left() + CARD_LETTER_X * style.scale, row.top);
        painter::text(&letter_ink(&letter, style), letter_size, at, &muted, window);
        if row.blank {
            let name = label(row.part.placeholder().into(), style.font_size, window);
            paint_label(
                &name,
                style.font_size,
                place(left, row.top),
                theme.muted,
                window,
            );
        }
    }
}

/// The dot grid under a note space: a dot every `grid` page units, or
/// every fifth one where they would crowd at a small zoom.
/// What a table paints on one piece, in page units: its rows' bands, the
/// x of each line between two columns, and whether the first band is the
/// header.
#[derive(Clone, PartialEq, Debug)]
pub struct TableGrid {
    pub bands: Vec<Bounds<Pixels>>,
    pub cols: Vec<Pixels>,
    pub header: bool,
}

/// A table as one frame shows it, in page units, for its handles.
#[derive(Clone, PartialEq, Debug)]
pub struct TableShape {
    /// The block, by its index in the frame.
    pub block: usize,
    /// Each column's left and right edge.
    pub cols: Vec<(Pixels, Pixels)>,
    /// Each row shown, by its index in the table, with its band.
    pub rows: Vec<(usize, Bounds<Pixels>)>,
    /// How many rows the table has, shown or not.
    pub row_count: usize,
    /// Its outline on each sheet or box it shows on, top to bottom.
    pub pieces: Vec<Bounds<Pixels>>,
    /// The top of the line box of the block right under it, when that
    /// block starts on the same sheet or in the same box.
    pub below: Option<Pixels>,
    /// In a box, the room left of it inside the box's frame; on a sheet
    /// `None`, as the margin is wide.
    pub gutter: Option<Pixels>,
}

/// A table's grid: a faint fill under its header, one window pixel in the
/// border colour round it, between its rows, and between its columns.
fn paint_table_grid(grid: &TableGrid, view: &ViewMap, theme: &Theme, window: &mut Window) {
    let (Some(first), Some(last)) = (grid.bands.first(), grid.bands.last()) else {
        return;
    };
    let whole = view.rect(Bounds::from_corners(first.origin, last.bottom_right()));
    let snap = |rect: Bounds<Pixels>| {
        Bounds::from_corners(
            point(rect.left().round(), rect.top().round()),
            point(rect.right().round(), rect.bottom().round()),
        )
    };
    let whole = snap(whole);
    // The design's 8 px outer corner, which the header's fill follows.
    let round = px(crate::ui::R3) * view.zoom;
    if grid.header {
        let header = snap(view.rect(*first));
        window.paint_quad(fill(header, theme.well_2).corner_radii(gpui::Corners {
            top_left: round,
            top_right: round,
            bottom_left: px(0.),
            bottom_right: px(0.),
        }));
    }
    let line = theme.line;
    for band in grid.bands.iter().skip(1) {
        let y = view.rect(*band).top().round();
        window.paint_quad(fill(
            Bounds::new(point(whole.left(), y), size(whole.size.width, px(1.))),
            line,
        ));
    }
    for x in &grid.cols {
        let x = view.point(point(*x, first.top())).x.round();
        window.paint_quad(fill(
            Bounds::new(point(x, whole.top()), size(px(1.), whole.size.height)),
            line,
        ));
    }
    window.paint_quad(
        fill(whole, transparent_black())
            .corner_radii(round)
            .border_widths(px(1.))
            .border_color(line),
    );
}

fn paint_grid(grid: f32, view: &ViewMap, theme: &Theme, window: &mut Window) {
    const CROWDED: f32 = 10.;
    const DOT: f32 = 1.5;
    let mut step = grid;
    while step * view.zoom < CROWDED {
        step *= 5.;
    }
    let shown = view.page_bounds();
    let (l, t) = (f32::from(shown.left()), f32::from(shown.top()));
    let (r, b) = (f32::from(shown.right()), f32::from(shown.bottom()));
    let dot = px(DOT);
    let color = theme.line_2;
    let mut y = (t / step).floor() * step;
    while y <= b {
        let mut x = (l / step).floor() * step;
        while x <= r {
            let at = view.to_window(PagePoint::new(x, y));
            window.paint_quad(fill(
                Bounds::new(at - point(dot, dot) / 2., size(dot, dot)),
                color,
            ));
            x += step;
        }
        y += step;
    }
}

/// "Suspended" in a suspended card face's top-right corner.
fn paint_suspended(
    face: &FacePiece,
    style: &BlockStyle,
    view: &ViewMap,
    theme: &Theme,
    window: &mut Window,
) {
    let words = label(tr("Suspended").into(), CARD_LETTER_SIZE, window);
    let x = face.frame.right() - style.right - words.width;
    let at = Place {
        origin: view.point(point(x, face.frame.top() + px(2.))),
        line_height: style.line_height,
        zoom: view.zoom,
        text_zoom: view.text_zoom,
    };
    paint_label(&words, CARD_LETTER_SIZE, at, theme.muted, window);
}

/// The colour of a card's edge: its own from the tag palette, or a quiet
/// grey when it has none.
pub fn card_edge(color: Option<TagColor>, theme: &Theme) -> Hsla {
    color.map_or(theme.tab_stroke, |color| theme.tag(color).1)
}

/// The strip down a card's left edge, in its colour, rounded where the
/// card's frame is.
pub(super) fn paint_card_edge(
    frame: Bounds<Pixels>,
    top: bool,
    bottom: bool,
    color: Hsla,
    view: &ViewMap,
    window: &mut Window,
) {
    let radius = PANEL_RADIUS * view.zoom;
    let round = |yes: bool| if yes { radius } else { px(0.) };
    let strip = Bounds::new(frame.origin, size(CARD_EDGE, frame.size.height));
    window.paint_quad(fill(view.rect(strip), color).corner_radii(Corners {
        top_left: round(top),
        top_right: px(0.),
        bottom_right: px(0.),
        bottom_left: round(bottom),
    }));
}

/// The size of a card's Q and A, which follow its box's text size.
pub(super) fn card_letter_size(style: &BlockStyle) -> Pixels {
    CARD_LETTER_SIZE * style.scale
}

/// A card letter's ink on the baseline its row's text sits on, which is
/// lower in the line box than a smaller font's own.
pub(super) fn letter_ink(letter: &ShapedLine, style: &BlockStyle) -> RowInk {
    let mut ink = label_ink(letter, style.line_height);
    let scale = style.font_size / card_letter_size(style);
    let (ascent, descent) = (letter.ascent * scale, letter.descent * scale);
    ink.baseline = (style.line_height - ascent - descent) / 2. + ascent;
    ink
}

/// A picked box's outline, in screen pixels.
fn add(total: Option<Duration>, took: Option<Duration>) -> Option<Duration> {
    match (total, took) {
        (Some(a), Some(b)) => Some(a + b),
        (a, b) => a.or(b),
    }
}

/// How far the card at `block` has turned, while it flips.
fn turning_block(overlay: &Overlay, block: usize) -> Option<f32> {
    overlay
        .flip
        .filter(|(flipping, _)| *flipping == block)
        .map(|(_, done)| done)
}

/// An image on a card's face, as large as fits `room`, in page units, at
/// its own shape and never above its own size, from its left edge. A
/// placeholder fills `room` until it is ready.
fn paint_face_image(
    room: Bounds<Pixels>,
    paint: Option<&ImagePaint>,
    view: &ViewMap,
    theme: &Theme,
    window: &mut Window,
) {
    let fitted = match paint {
        Some(ImagePaint::Ready(image)) => {
            let own = image.size(0);
            let (w, h) = (own.width.0.max(1) as f32, own.height.0.max(1) as f32);
            let scale = (f32::from(room.size.width) / w)
                .min(f32::from(room.size.height) / h)
                .min(1.);
            Bounds::new(room.origin, size(px(w * scale), px(h * scale)))
        }
        _ => room,
    };
    paint_image(view.rect(fitted), paint, theme, window);
}

/// An image at `rect` on screen: its copy when ready, a hairline frame on
/// the paper's colour while it decodes or waits for its upload, and a muted
/// frame when its file is missing or can't be read. Each fills the image's
/// exact size, so nothing moves when the copy arrives.
fn paint_image(
    rect: Bounds<Pixels>,
    paint: Option<&ImagePaint>,
    theme: &Theme,
    window: &mut Window,
) {
    let (ground, border) = match paint {
        Some(ImagePaint::Ready(image)) => {
            if window
                .paint_image(rect, rect, Corners::default(), image.clone(), 0, false)
                .is_ok()
            {
                return;
            }
            (theme.chrome, theme.muted)
        }
        Some(ImagePaint::Failed(_)) => (theme.chrome, theme.muted),
        Some(ImagePaint::Waiting) | None => (theme.surface, theme.border),
    };
    window.paint_quad(
        fill(rect, ground)
            .border_widths(px(1.))
            .border_color(border),
    );
}

/// A picked image's outline, just outside it so the image shows whole, and
/// its corner handle, a square on the bottom-right corner, in screen pixels.
fn paint_pick(rect: Bounds<Pixels>, theme: &Theme, window: &mut Window) {
    let edge = px(2.);
    window.paint_quad(quad(
        rect.dilate(edge),
        px(0.),
        transparent_black(),
        edge,
        theme.accent,
        BorderStyle::Solid,
    ));
    paint_image_handle(rect, theme, window);
}

fn paint_image_handle(rect: Bounds<Pixels>, theme: &Theme, window: &mut Window) {
    let handle = Bounds::centered_at(rect.bottom_right(), size(IMAGE_HANDLE, IMAGE_HANDLE));
    window.paint_quad(
        fill(handle, theme.accent)
            .border_widths(px(1.5))
            .border_color(theme.surface),
    );
}

/// A card box's paper and edge, the same for every box as the design's
/// new box has them: the paper, the note's own white or its dark, and the
/// hairline. A colour someone picks for the box paints over the paper. A
/// box that is a lone card keeps the card's own paper.
pub fn box_paper(lone_card: bool, theme: &Theme) -> (Hsla, Hsla) {
    match lone_card {
        true => (theme.card, theme.line),
        false => (theme.raised, theme.line),
    }
}

/// The least zoom at which a card box casts its shadow.
const SHADOW_ZOOM: f32 = 0.8;

/// The design's shadow under a card box at `zoom`: the small one at
/// rest, the medium one while the pointer is on it (`lifted`). The box's
/// own edge stands for the shadow's hairline ring, so only the drop paints.
fn box_shadows(zoom: f32, lifted: bool, theme: &Theme) -> Vec<gpui::BoxShadow> {
    theme
        .shadow(if lifted { 2 } else { 1 })
        .into_iter()
        .filter(|shadow| shadow.blur_radius > px(0.))
        .map(|shadow| gpui::BoxShadow {
            offset: shadow.offset * zoom,
            blur_radius: shadow.blur_radius * zoom,
            spread_radius: shadow.spread_radius * zoom,
            ..shadow
        })
        .collect()
}

/// Where a card box's remove button sits, in page units, from its
/// outline: in its top right corner, as the design's 23 point button.
pub fn box_remove_spot(outline: Bounds<Pixels>) -> Point<Pixels> {
    point(outline.right() - px(18.), outline.top() + px(14.))
}

/// How far around its spot the remove button takes a press, in page units:
/// half the design's button.
pub const BOX_REMOVE_REACH: f32 = 11.5;

/// A card box's remove button, an `×` in its top right corner, which shows
/// while the box is awake. `lit` while the pointer is on it, a pale square
/// behind it as the design's buttons have on hover.
fn paint_box_remove(
    outline: Bounds<Pixels>,
    view: &ViewMap,
    lit: bool,
    theme: &Theme,
    window: &mut Window,
) {
    let spot = box_remove_spot(outline);
    if lit {
        let button = px(BOX_REMOVE_REACH * 2.);
        let rect = view.rect(Bounds::centered_at(spot, size(button, button)));
        window.paint_quad(fill(rect, theme.hover).corner_radii(px(7.) * view.zoom));
    }
    let side = px(15.);
    let rect = view.rect(Bounds::centered_at(spot, size(side, side)));
    super::icons::paint(
        super::icons::CLOSE,
        super::icons::Pen::sized(f32::from(rect.size.width)),
        if lit { theme.text } else { theme.muted },
        rect,
        window,
    );
}

/// The ring round a box being written in: its edge in the accent and a
/// soft band of the accent outside it.
fn paint_focus_ring(rect: Bounds<Pixels>, radius: Pixels, theme: &Theme, window: &mut Window) {
    let band = px(3.);
    window.paint_quad(quad(
        rect.dilate(band),
        radius + band,
        transparent_black(),
        band,
        theme.accent.opacity(0.16),
        BorderStyle::Solid,
    ));
    paint_border(rect, radius, theme.accent, window);
}

/// A card box's resize corner, a small accent square on its bottom right.
fn paint_size_corner(rect: Bounds<Pixels>, theme: &Theme, window: &mut Window) {
    let side = px(13.);
    let square = Bounds::centered_at(point(rect.right(), rect.bottom()), size(side, side));
    window.paint_quad(
        fill(square, theme.accent)
            .corner_radii(px(4.))
            .border_widths(px(2.))
            .border_color(theme.surface),
    );
}

fn paint_outline(rect: Bounds<Pixels>, radius: Pixels, theme: &Theme, window: &mut Window) {
    window.paint_quad(quad(
        rect,
        radius,
        transparent_black(),
        px(1.5),
        theme.accent,
        BorderStyle::Solid,
    ));
}

/// A box's border, in screen pixels at any zoom, its corners rounded by
/// `radius`.
fn paint_border(rect: Bounds<Pixels>, radius: Pixels, color: Hsla, window: &mut Window) {
    window.paint_quad(quad(
        rect,
        radius,
        transparent_black(),
        px(1.),
        color,
        BorderStyle::Solid,
    ));
}

/// Where each side's connection handle sits around a box on screen.
fn connectors(rect: Bounds<Pixels>) -> [(BoxSide, Point<Pixels>); 4] {
    let centre = rect.center();
    [
        (BoxSide::Top, point(centre.x, rect.top() - CONNECTOR_TOP)),
        (
            BoxSide::Right,
            point(rect.right() + CONNECTOR_RIGHT, centre.y),
        ),
        (
            BoxSide::Bottom,
            point(centre.x, rect.bottom() + CONNECTOR_OTHER),
        ),
        (
            BoxSide::Left,
            point(rect.left() - CONNECTOR_OTHER, centre.y),
        ),
    ]
}

/// The four handles a connection starts from, with `lit` in the accent.
fn paint_connectors(
    rect: Bounds<Pixels>,
    lit: Option<BoxSide>,
    theme: &Theme,
    window: &mut Window,
) {
    for (side, spot) in connectors(rect) {
        paint_connector(spot, lit == Some(side), theme, window);
    }
}

/// One connection handle, a dot on screen, filled in the accent when lit.
fn paint_connector(spot: Point<Pixels>, lit: bool, theme: &Theme, window: &mut Window) {
    let dot = Bounds::centered_at(spot, size(CONNECTOR_SIZE, CONNECTOR_SIZE));
    let color = if lit { theme.accent } else { theme.sheet };
    window.paint_quad(
        fill(dot, color)
            .corner_radii(CONNECTOR_SIZE / 2.)
            .border_widths(px(1.5))
            .border_color(theme.accent),
    );
}

/// The connections, each run of one colour as one path. A picked one paints
/// last, in the accent, over the others.
/// Each label on the canvas's colour at its curve's middle, over the boxes.
/// A view too far out to read text shows none.
fn paint_line_labels(
    view: &ViewMap,
    lines: &[LinePaint],
    text: Text,
    theme: &Theme,
    window: &mut Window,
) {
    if text == Text::Bars {
        return;
    }
    for line in lines.iter().filter(|line| !line.label.is_empty()) {
        let shaped = label(line.label.clone(), LINE_LABEL_SIZE, window);
        let [x, y] = line.drawn.middle.map(px);
        let width = shaped.width + LINE_LABEL_PAD * 2.;
        let ground = Bounds::new(
            point(x - width / 2., y - LINE_LABEL_HEIGHT / 2.),
            size(width, LINE_LABEL_HEIGHT),
        );
        window.paint_quad(fill(view.rect(ground), theme.surface).corner_radii(px(4.)));
        let place = Place {
            origin: view.point(point(ground.left() + LINE_LABEL_PAD, ground.top())),
            line_height: LINE_LABEL_HEIGHT,
            zoom: view.zoom,
            text_zoom: view.text_zoom,
        };
        let color = if line.picked {
            theme.accent
        } else {
            line.color
        };
        paint_label(&shaped, LINE_LABEL_SIZE, place, color, window);
    }
}

/// Each frame, oldest first: its fill, its edge, and its title on a band of
/// the canvas's colour over its top-left corner.
fn paint_frames(view: &ViewMap, frames: &[FramePaint], text: Text, window: &mut Window) {
    for frame in frames {
        let rect = view.rect(frame.rect);
        let radius = FRAME_RADIUS * view.zoom;
        if let Some(inside) = frame.fill {
            window.paint_quad(fill(rect, inside).corner_radii(radius));
        }
        window.paint_quad(quad(
            rect,
            radius,
            transparent_black(),
            px(1.5),
            frame.edge,
            BorderStyle::Solid,
        ));
        if text == Text::Bars || frame.renaming || frame.title.is_empty() {
            continue;
        }
        let shaped = label(frame.title.clone(), FRAME_TITLE_SIZE, window);
        let band = frame_title_band(frame.rect, shaped.width);
        // The title sits on a tab in the frame's colour.
        let tab = frame.edge.opacity(FRAME_TAB_ALPHA);
        window.paint_quad(fill(view.rect(band), tab).corner_radii(FRAME_TAB_RADIUS * view.zoom));
        let place = Place {
            origin: view.point(point(band.left() + LINE_LABEL_PAD, band.top())),
            line_height: LINE_LABEL_HEIGHT,
            zoom: view.zoom,
            text_zoom: view.text_zoom,
        };
        paint_label(&shaped, FRAME_TITLE_SIZE, place, frame.edge, window);
    }
}

/// The box around a selection, or a marquee: a light tint under a dashed
/// edge, as the lasso's selection shows.
fn paint_dashed(rect: Bounds<Pixels>, theme: &Theme, window: &mut Window) {
    window.paint_quad(quad(
        rect,
        px(3.),
        theme.selection.opacity(0.35),
        px(1.),
        theme.muted,
        BorderStyle::Dashed,
    ));
}

/// A picked box's handles, small squares in screen pixels on its outline,
/// as a picked shape has: on a text box's four corners and, when it is
/// tall enough to leave them room, the middle of its left and right edges,
/// which a drag of either side resizes; and on an image box's four corners.
fn paint_box_handles(rect: Bounds<Pixels>, image: bool, theme: &Theme, window: &mut Window) {
    let (l, r, t, b) = (rect.left(), rect.right(), rect.top(), rect.bottom());
    let mid = t + rect.size.height / 2.;
    let mut spots = vec![point(l, t), point(r, t), point(l, b), point(r, b)];
    if !image && rect.size.height > BOX_HANDLE * 5. {
        spots.extend([point(l, mid), point(r, mid)]);
    }
    for spot in spots {
        let square = Bounds::centered_at(spot, size(BOX_HANDLE, BOX_HANDLE));
        window.paint_quad(
            fill(square, theme.sheet)
                .corner_radii(px(2.))
                .border_widths(px(1.5))
                .border_color(theme.accent),
        );
    }
}

pub(super) fn label(text: SharedString, font_size: Pixels, window: &Window) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: font(UI_FONT),
        color: black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text, font_size, &[run], None)
}

/// The one mapping between page units and window pixels: the zoom, where
/// page x 0 goes across the viewport, and the page-unit y at the viewport
/// top.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct ViewMap {
    viewport: Bounds<Pixels>,
    zoom: f32,
    /// The scale glyphs rasterize at. Pages uses `zoom`. A canvas uses the
    /// zoom step nearest it, so a pinch between steps makes no new glyph
    /// sizes.
    text_zoom: f32,
    across: Across,
    top: Pixels,
}

/// Where page x 0 goes across the viewport.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Across {
    /// A sheet this wide sits centred, as on Pages, whatever the zoom.
    Centred(Pixels),
    /// The page-unit x at the viewport's left edge, as a canvas pans.
    Left(Pixels),
}

impl Default for Across {
    fn default() -> Across {
        Across::Centred(px(0.))
    }
}

impl ViewMap {
    pub fn at(self, top: Pixels) -> ViewMap {
        ViewMap { top, ..self }
    }

    pub fn viewport(&self) -> Bounds<Pixels> {
        self.viewport
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    /// The page y at the viewport's top.
    pub fn top(&self) -> Pixels {
        self.top
    }

    pub(super) fn text_zoom(&self) -> f32 {
        self.text_zoom
    }

    /// What the viewport shows, in page units.
    pub fn page_bounds(&self) -> Bounds<Pixels> {
        let origin = self.to_page(self.viewport.origin).0;
        Bounds::new(origin, self.viewport.size / self.zoom)
    }

    /// The top that puts `after` where `before` is on screen now.
    pub fn follow(&self, before: PageRect, after: PageRect) -> Pixels {
        self.top + after.0.top() - before.0.top()
    }

    /// The viewport's height in page units.
    pub fn height(&self) -> Pixels {
        self.viewport.size.height / self.zoom
    }

    /// The point `part` of the way down what the viewport shows, from 0 at
    /// its top to 1 at its bottom, kept `REVEAL_MARGIN` inside both so a
    /// caret put there doesn't scroll the view, at the middle across.
    pub fn down_the_view(&self, part: f32) -> PagePoint {
        let bounds = self.page_bounds();
        let margin = self.page_length(REVEAL_MARGIN + px(4.));
        let room = (bounds.size.height - margin * 2.).max(px(0.));
        PagePoint(point(
            bounds.center().x,
            bounds.top() + margin + room * part.clamp(0., 1.),
        ))
    }

    /// A screen distance, such as a wheel step, in page units.
    pub fn page_length(&self, screen: Pixels) -> Pixels {
        screen / self.zoom
    }

    pub fn to_page(self, at: Point<Pixels>) -> PagePoint {
        let x = match self.across {
            Across::Centred(_) => (at.x - self.left()) / self.zoom,
            Across::Left(left) => (at.x - self.viewport.left()) / self.zoom + left,
        };
        PagePoint(point(
            x,
            (at.y - self.viewport.top()) / self.zoom + self.top,
        ))
    }

    pub fn to_screen(self, rect: PageRect) -> Bounds<Pixels> {
        self.rect(rect.0)
    }

    pub fn to_window(self, at: PagePoint) -> Point<Pixels> {
        self.point(at.0)
    }

    /// Whether `at` is in the viewport, `REVEAL_MARGIN` from its top and
    /// bottom edges.
    pub fn shows(&self, at: PagePoint) -> bool {
        let margin = self.page_length(REVEAL_MARGIN);
        at.0.y >= self.top + margin && at.0.y <= self.top + self.height() - margin
    }

    /// The top that puts `at` in the middle of the viewport.
    pub fn centred_on(&self, at: PagePoint) -> Pixels {
        at.0.y - self.height() / 2.
    }

    /// The top that shows `caret` with `REVEAL_MARGIN` to spare, moving as
    /// little as possible from this view's top.
    pub fn reveal(&self, caret: PageRect) -> Pixels {
        let margin = self.page_length(REVEAL_MARGIN);
        let caret = caret.0;
        if caret.top() - margin < self.top {
            caret.top() - margin
        } else if caret.bottom() + margin > self.top + self.height() {
            caret.bottom() + margin - self.height()
        } else {
            self.top
        }
    }

    /// `reveal`, with `head` page units at the view's top and `foot` at
    /// its bottom counted as out of view, as the page's bar and the Dock
    /// cover them.
    pub fn reveal_over(&self, caret: PageRect, head: Pixels, foot: Pixels) -> Pixels {
        let viewport = Bounds::new(
            self.viewport.origin,
            size(
                self.viewport.size.width,
                (self.viewport.size.height - (head + foot) * self.zoom).max(px(1.)),
            ),
        );
        let short = ViewMap {
            viewport,
            top: self.top + head,
            ..*self
        };
        short.reveal(caret) - head
    }

    /// The top that puts the middle of `caret` at the view's middle.
    pub fn centre(&self, caret: PageRect) -> Pixels {
        caret.0.center().y - self.height() / 2.
    }

    /// The page x at the viewport's left edge while a note page's sheet is
    /// wider than its pane, and `None` while the sheet sits centred.
    pub fn left_edge(&self) -> Option<Pixels> {
        match self.across {
            Across::Left(left) => Some(left),
            Across::Centred(_) => None,
        }
    }

    /// The left edge that shows `caret` with `REVEAL_MARGIN` to spare,
    /// moving as little as possible, while the sheet is wider than the pane.
    pub fn reveal_left(&self, caret: PageRect) -> Option<Pixels> {
        let left = self.left_edge()?;
        let margin = self.page_length(REVEAL_MARGIN);
        let span = self.page_length(self.viewport.size.width);
        let caret = caret.0;
        Some(if caret.left() - margin < left {
            caret.left() - margin
        } else if caret.right() + margin > left + span {
            caret.right() + margin - span
        } else {
            left
        })
    }

    /// The window x of page x 0 for a centred sheet.
    fn left(&self) -> Pixels {
        let width = match self.across {
            Across::Centred(width) => width,
            Across::Left(_) => px(0.),
        };
        self.viewport.left() + (self.viewport.size.width - width * self.zoom) / 2.
    }

    pub(super) fn point(&self, at: Point<Pixels>) -> Point<Pixels> {
        let x = match self.across {
            Across::Centred(_) => self.left() + at.x * self.zoom,
            Across::Left(left) => self.viewport.left() + (at.x - left) * self.zoom,
        };
        point(x, self.viewport.top() + (at.y - self.top) * self.zoom)
    }

    pub(super) fn rect(&self, rect: Bounds<Pixels>) -> Bounds<Pixels> {
        Bounds::new(
            self.point(rect.origin),
            size(rect.size.width * self.zoom, rect.size.height * self.zoom),
        )
    }

    /// `path`, in page units from `origin`, in window pixels: one multiply
    /// and add per coordinate.
    fn path(&self, origin: Point<Pixels>, path: &Path<Pixels>) -> Path<Pixels> {
        self.path_with_room(origin, path, path.vertices.len())
    }

    /// `path` mapped as `path` maps it, with room for `vertices` in all,
    /// for the paths a run joins to it.
    fn path_with_room(
        &self,
        origin: Point<Pixels>,
        path: &Path<Pixels>,
        vertices: usize,
    ) -> Path<Pixels> {
        let mut out = Path::new(self.point(origin));
        out.vertices = Vec::with_capacity(vertices);
        out.bounds = self.extend_vertices(&mut out.vertices, origin, path);
        out
    }

    /// Adds `path`, mapped as `path` maps it, to the triangles of `to`, so
    /// one path paints both.
    fn extend_path(&self, to: &mut Path<Pixels>, origin: Point<Pixels>, path: &Path<Pixels>) {
        let bounds = self.extend_vertices(&mut to.vertices, origin, path);
        to.bounds = to.bounds.union(&bounds);
    }

    /// Appends `path`'s vertices in window pixels to `vertices`, and returns
    /// their bounds.
    fn extend_vertices(
        &self,
        vertices: &mut Vec<PathVertex<Pixels>>,
        origin: Point<Pixels>,
        path: &Path<Pixels>,
    ) -> Bounds<Pixels> {
        let zoom = self.zoom;
        let at = self.point(origin);
        let map = |p: Point<Pixels>| point(at.x + p.x * zoom, at.y + p.y * zoom);
        vertices.extend(path.vertices.iter().map(|vertex| PathVertex {
            xy_position: map(vertex.xy_position),
            st_position: vertex.st_position,
            content_mask: Default::default(),
        }));
        Bounds::new(
            map(path.bounds.origin),
            size(
                path.bounds.size.width * zoom,
                path.bounds.size.height * zoom,
            ),
        )
    }
}

/// The zoom of canvas step `k`.
/// A note page's zoom levels, which `Ctrl+=` and `Ctrl+-` step through.
const PAGE_ZOOMS: [f32; 12] = [0.5, 0.67, 0.75, 0.8, 0.9, 1., 1.1, 1.25, 1.5, 1.75, 2., 2.5];

/// The largest zoom up to 1 that fits a sheet with `DESK_SIDE` on both
/// sides in `width`, in 1/40 steps: where a note page opens.
pub fn fit_zoom(width: Pixels) -> f32 {
    let fit = (width - DESK_SIDE * 2.) / A4.size.width;
    ((fit.min(1.) * ZOOM_STEPS).floor() / ZOOM_STEPS).max(1. / ZOOM_STEPS)
}

/// The zoom a note page shows at in a pane `width` wide, and whether that
/// is fit width: its own `zoom`, or, with `fit` on and the sheet at that
/// zoom wider than the pane, the zoom that fits the sheet's width with
/// `DESK_SIDE` either side, in 1/40 steps. Fitting scales the sheet and
/// never reflows it, and the note keeps its own zoom for a wider pane.
pub fn shown_page_zoom(zoom: f32, fit: bool, width: Pixels) -> (f32, bool) {
    let zoom = clamp_page_zoom(zoom);
    let room = width - DESK_SIDE * 2.;
    if !fit || A4.size.width * zoom <= room {
        return (zoom, false);
    }
    let fitted = ((room / A4.size.width) * ZOOM_STEPS).floor() / ZOOM_STEPS;
    (clamp_page_zoom(fitted.max(1. / ZOOM_STEPS)), true)
}

/// A note page's zoom held to its range, with anything unreadable at 1.
pub fn clamp_page_zoom(zoom: f32) -> f32 {
    match zoom.is_finite() && zoom > 0. {
        true => zoom.clamp(1. / ZOOM_STEPS, PAGE_ZOOMS[PAGE_ZOOMS.len() - 1]),
        false => 1.,
    }
}

/// The next note page zoom level in from `zoom`, or out when `steps` is
/// negative.
pub fn step_page_zoom(zoom: f32, steps: i32) -> f32 {
    let zoom = clamp_page_zoom(zoom);
    let near = 0.005;
    match steps.signum() {
        1 => PAGE_ZOOMS
            .iter()
            .copied()
            .find(|level| *level > zoom + near)
            .unwrap_or(PAGE_ZOOMS[PAGE_ZOOMS.len() - 1]),
        -1 => PAGE_ZOOMS
            .iter()
            .rev()
            .copied()
            .find(|level| *level < zoom - near)
            .unwrap_or_else(|| zoom.min(PAGE_ZOOMS[0])),
        _ => zoom,
    }
}

fn step_zoom(k: i32) -> f32 {
    2f32.powf(k as f32 / 8.)
}

/// The canvas step nearest `zoom`, inside the range.
fn nearest_step(zoom: f32) -> i32 {
    ((zoom.log2() * 8.).round() as i32).clamp(*CANVAS_STEPS.start(), *CANVAS_STEPS.end())
}

/// Where a canvas is viewed: the canvas point at the viewport's top-left
/// corner, and the zoom. A wheel notch or a pinch's end leaves the zoom on
/// a step, and a pinch moves it freely between the first and last steps.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CanvasView {
    corner: Point<Pixels>,
    zoom: f32,
}

impl CanvasView {
    /// Where it was last viewed, at the step nearest the saved zoom, or at
    /// 100% with the origin inset by `NEW_CANVAS_INSET`.
    pub fn open(saved: Option<Viewport>) -> CanvasView {
        let Some(saved) = saved else {
            let corner = px(-NEW_CANVAS_INSET);
            return CanvasView {
                corner: point(corner, corner),
                zoom: 1.,
            };
        };
        let edge = |v: f32| px(v.clamp(-CANVAS_EDGE, CANVAS_EDGE));
        let [x, y] = saved.corner();
        CanvasView {
            corner: point(edge(x), edge(y)),
            zoom: step_zoom(nearest_step(saved.zoom())),
        }
    }

    /// This view with its top `dy` screen pixels lower, as before the
    /// Ribbon's lines moved the note's view, which is the view to keep.
    pub fn before_shift(mut self, dy: Pixels) -> CanvasView {
        self.corner.y -= dy / self.zoom;
        self
    }

    /// What `Library::set_view` keeps.
    pub fn saved(&self) -> Option<Viewport> {
        Viewport::new([self.corner.x, self.corner.y].map(f32::from), self.zoom)
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    /// The top-left corner in canvas units.
    pub fn corner_coords(&self) -> [f32; 2] {
        [f32::from(self.corner.x), f32::from(self.corner.y)]
    }

    /// Puts the view where a PDF pane shows its pages, at any zoom.
    pub fn set(&mut self, corner: [f32; 2], zoom: f32) {
        self.corner = point(px(corner[0]), px(corner[1]));
        if zoom.is_finite() && zoom > 0. {
            self.zoom = zoom;
        }
    }

    pub fn map(&self, viewport: Bounds<Pixels>) -> ViewMap {
        ViewMap {
            viewport,
            zoom: self.zoom,
            text_zoom: step_zoom(nearest_step(self.zoom)),
            across: Across::Left(self.corner.x),
            top: self.corner.y,
        }
    }

    /// Moves what the view shows by `by` window pixels, as a drag that far
    /// would.
    pub fn pan(&mut self, by: Point<Pixels>, viewport: Bounds<Pixels>) {
        self.corner -= by / self.zoom;
        self.clamp(viewport);
    }

    /// Zooms `steps` steps in, or out when negative, from the step nearest
    /// the zoom, keeping the canvas point under `around` where it is.
    pub fn step(&mut self, steps: i32, around: Point<Pixels>, viewport: Bounds<Pixels>) {
        let k = nearest_step(self.zoom).saturating_add(steps);
        let k = k.clamp(*CANVAS_STEPS.start(), *CANVAS_STEPS.end());
        self.zoom_to(step_zoom(k), around, viewport);
    }

    /// Scales the zoom by `factor` around `around`, as a pinch does, within
    /// the first and last steps.
    pub fn scale(&mut self, factor: f32, around: Point<Pixels>, viewport: Bounds<Pixels>) {
        let (min, max) = (
            step_zoom(*CANVAS_STEPS.start()),
            step_zoom(*CANVAS_STEPS.end()),
        );
        self.zoom_to((self.zoom * factor).clamp(min, max), around, viewport);
    }

    /// Pans as little as it can to show `rect` with `REVEAL_MARGIN` to
    /// spare on every side, as a caret that moved out of view needs.
    pub fn reveal(&mut self, rect: PageRect, viewport: Bounds<Pixels>) {
        let margin = REVEAL_MARGIN / self.zoom;
        let span = viewport.size / self.zoom;
        let fit = |corner: Pixels, low: Pixels, high: Pixels, span: Pixels| {
            if low - margin < corner {
                low - margin
            } else if high + margin > corner + span {
                high + margin - span
            } else {
                corner
            }
        };
        let rect = rect.0;
        self.corner = point(
            fit(self.corner.x, rect.left(), rect.right(), span.width),
            fit(self.corner.y, rect.top(), rect.bottom(), span.height),
        );
        self.clamp(viewport);
    }

    /// Pans so the centre of `bounds`, in page units, is at the view's
    /// centre, at the same zoom.
    pub fn centre(&mut self, bounds: Bounds<Pixels>, viewport: Bounds<Pixels>) {
        self.corner =
            bounds.center() - point(viewport.size.width, viewport.size.height) / 2. / self.zoom;
        self.clamp(viewport);
    }

    /// Shows the whole of `bounds`, in page units, at the largest step that
    /// fits it with `REVEAL_MARGIN` to spare, never above 100%, centred.
    pub fn fit(&mut self, bounds: Bounds<Pixels>, viewport: Bounds<Pixels>) {
        let room = |view: Pixels, span: Pixels| {
            let span = f32::from(span).max(1.);
            (f32::from(view) - 2. * f32::from(REVEAL_MARGIN)).max(1.) / span
        };
        let fit = room(viewport.size.width, bounds.size.width)
            .min(room(viewport.size.height, bounds.size.height))
            .min(1.);
        let k = (fit.log2() * 8.).floor() as i32;
        self.zoom = step_zoom(k.clamp(*CANVAS_STEPS.start(), *CANVAS_STEPS.end()));
        self.centre(bounds, viewport);
    }

    /// Zooms to 100% around `around`.
    pub fn actual_size(&mut self, around: Point<Pixels>, viewport: Bounds<Pixels>) {
        self.zoom_to(1., around, viewport);
    }

    /// Moves the zoom to its nearest step around `around`, as a pinch ends.
    pub fn snap(&mut self, around: Point<Pixels>, viewport: Bounds<Pixels>) {
        self.step(0, around, viewport);
    }

    /// Zooms to `zoom` around `around`, as the Zoom dialog's steps do.
    pub fn zoom_to(&mut self, zoom: f32, around: Point<Pixels>, viewport: Bounds<Pixels>) {
        if !(zoom.is_finite() && zoom > 0.) {
            return;
        }
        let from_corner = around - viewport.origin;
        let under = self.corner + from_corner / self.zoom;
        self.zoom = zoom;
        self.corner = under - from_corner / zoom;
        self.clamp(viewport);
    }

    /// Smoothly interpolates between `from` and `to` using ease-out cubic
    /// perceptual log-zoom and viewport-center pan so zoom-around-centre stays
    /// completely drift-free.
    pub fn interpolate(from: CanvasView, to: CanvasView, t: f32, viewport: Bounds<Pixels>) -> Self {
        if t <= 0. {
            return from;
        }
        if t >= 1. {
            return to;
        }
        let e = motion::ease_out_cubic(t);
        let zoom = if (to.zoom - from.zoom).abs() < 1e-6 || from.zoom <= 0. || to.zoom <= 0. {
            to.zoom
        } else {
            from.zoom * (to.zoom / from.zoom).powf(e)
        };
        let half = point(viewport.size.width / 2., viewport.size.height / 2.);
        let from_center = from.corner + half / from.zoom;
        let to_center = to.corner + half / to.zoom;
        let center = point(
            from_center.x + (to_center.x - from_center.x) * e,
            from_center.y + (to_center.y - from_center.y) * e,
        );
        let mut view = CanvasView {
            corner: center - half / zoom,
            zoom,
        };
        view.clamp(viewport);
        view
    }

    /// Keeps the whole view inside the canvas edge, as a pan or a zoom
    /// does, and as each frame does for a view that opened or a viewport
    /// that grew.
    pub fn clamp(&mut self, viewport: Bounds<Pixels>) {
        let span = viewport.size / self.zoom;
        let fit = |v: Pixels, span: Pixels| {
            px(f32::from(v).clamp(
                -CANVAS_EDGE,
                (CANVAS_EDGE - f32::from(span)).max(-CANVAS_EDGE),
            ))
        };
        self.corner = point(
            fit(self.corner.x, span.width),
            fit(self.corner.y, span.height),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::layout::{AnswerRows, CardRows, Row};
    use flumen_model::BlockKind;

    fn id(n: u8) -> BlockId {
        BlockId::from_bytes(&[n; 16]).unwrap()
    }

    /// A 300 x 196 sheet with 20 margins, 10 of gap and 10 of desk: text
    /// starts at y 30 + 206 per page and ends at 186 + 206 per page, so a
    /// page holds exactly six 26-unit rows.
    fn small() -> Surface {
        Surface {
            paper: Paper {
                size: size(px(300.), px(196.)),
                margin: px(20.),
                gap: px(10.),
                desk: px(10.),
                head: px(0.),
                tags: px(0.),
                top: px(20.),
                flow: false,
                least: px(0.),
            },
        }
    }

    /// `rows` rows of two bytes each, ten units per byte.
    fn layout(kind: BlockKind, rows: u32) -> Metrics {
        let rows = (0..rows)
            .map(|ix| Row {
                line: 0,
                bytes: ix * 2..ix * 2 + 2,
                stops: vec![
                    (ix * 2, px(0.)),
                    (ix * 2 + 1, px(10.)),
                    (ix * 2 + 2, px(20.)),
                ],
                cells: vec![],
            })
            .collect();
        Metrics::Measured(Rc::new(BlockLayout::from_rows(rows, BlockStyle::of(kind))))
    }

    fn guess(kind: BlockKind, rows: usize) -> Metrics {
        Metrics::Estimated {
            style: BlockStyle::of(kind),
            rows: NonZeroUsize::new(rows).unwrap(),
        }
    }

    fn place(blocks: Vec<(Metrics, Marker)>) -> Frame {
        small().place(
            blocks
                .into_iter()
                .enumerate()
                .map(|(ix, (metrics, marker))| Placed {
                    id: id(ix as u8 + 1),
                    metrics,
                    marker,
                    spare: false,
                })
                .collect(),
        )
    }

    fn paragraph(rows: u32) -> (Metrics, Marker) {
        (layout(BlockKind::Paragraph, rows), Marker::None)
    }

    fn pieces(frame: &Frame) -> Vec<(usize, usize, Range<usize>, f32)> {
        frame
            .pieces
            .iter()
            .map(|p| (p.block, p.page, p.rows.clone(), p.origin.y.into()))
            .collect()
    }

    fn spot(block: usize, offset: u32) -> Spot {
        Spot { block, offset }
    }

    fn at(x: f32, y: f32) -> PagePoint {
        PagePoint(point(px(x), px(y)))
    }

    #[test]
    fn a_layer_of_paths_and_dots_paints_one_kind_in_stroke_order() {
        let view = ViewMap {
            viewport: Bounds::new(point(px(0.), px(0.)), size(px(300.), px(300.))),
            zoom: 1.,
            text_zoom: 1.,
            across: Across::Left(px(0.)),
            top: px(0.),
        };
        let path = || {
            InkMark::Path(Rc::new(super::super::ink::tessellate(
                &[[0., 0.], [10., 10.]],
                flumen_model::InkWidth::Medium,
            )))
        };
        let dot = || InkMark::Dot(rect(20., 20., 23., 23.));
        let (black, red) = (gpui::black(), gpui::red());
        let ink = |mark, color| PlacedInk {
            seq: 0,
            on: InkOn::Canvas,
            origin: at(0., 0.),
            mark,
            color,
            gradient: None,
        };
        let kinds = |layer: Vec<PlacedInk>| -> Vec<(bool, usize, bool)> {
            let layer: Vec<&PlacedInk> = layer.iter().collect();
            layer_marks(&view, &layer)
                .iter()
                .map(|(mark, color)| match mark {
                    Mark::Path(path) => (false, path.vertices.len(), *color == red.into()),
                    Mark::Dot(_) => (true, 0, *color == red.into()),
                })
                .collect()
        };
        let line = path();
        let InkMark::Path(made) = &line else {
            unreachable!()
        };
        let n = made.vertices.len();
        assert_eq!(
            kinds(vec![
                ink(path(), black),
                ink(dot(), black),
                ink(dot(), red),
                ink(path(), black)
            ]),
            vec![(false, n + 6, false), (false, 6, true), (false, n, false)],
            "a mixed layer paints only paths: each dot is a square in its colour's run, in order"
        );
        assert_eq!(
            kinds(vec![ink(dot(), black), ink(dot(), red)]),
            vec![(true, 0, false), (true, 0, true)],
            "a layer of only dots paints round quads"
        );
    }

    #[test]
    fn a_block_too_long_for_a_sheet_continues_on_the_next() {
        let frame = place(vec![paragraph(8), paragraph(1)]);
        assert_eq!(
            pieces(&frame),
            vec![(0, 0, 0..6, 30.), (0, 1, 6..8, 236.), (1, 1, 0..1, 296.)],
            "six rows fill the first sheet; the paragraph after keeps its space before"
        );
        assert_eq!(frame.pages(), 2);
        assert_eq!(
            frame.height(),
            px(422.),
            "the second sheet ends at 412, then desk"
        );
    }

    #[test]
    fn space_before_collapses_at_a_sheet_top() {
        let frame = place(vec![paragraph(6), paragraph(1)]);
        assert_eq!(pieces(&frame), vec![(0, 0, 0..6, 30.), (1, 1, 0..1, 236.)]);
    }

    #[test]
    fn an_exact_fill_makes_no_empty_sheet() {
        let frame = place(vec![paragraph(6)]);
        assert_eq!(frame.pages(), 1);
        assert_eq!(frame.height(), px(216.));
    }

    #[test]
    fn a_code_block_pads_and_rounds_only_its_real_ends() {
        let frame = place(vec![
            paragraph(4),
            (
                layout(BlockKind::Code(flumen_model::CodeLang::Plain), 5),
                Marker::None,
            ),
        ]);
        assert_eq!(
            pieces(&frame),
            vec![(0, 0, 0..4, 30.), (1, 0, 0..1, 164.), (1, 1, 1..5, 236.)],
            "a 22-unit row after 8 before and 22 pad fits at 164; the next would end at 208"
        );
        let panels: Vec<(f32, f32, f32, bool, bool)> = frame
            .pieces
            .iter()
            .filter_map(|piece| frame.panel(piece))
            .map(|(b, first, last)| {
                (
                    b.top().into(),
                    b.size.height.into(),
                    b.size.width.into(),
                    first,
                    last,
                )
            })
            .collect();
        assert_eq!(
            panels,
            vec![
                (142., 44., 260., true, false),
                (236., 110., 260., false, true)
            ],
            "pad above the first row and below the last, none at the cut"
        );
    }

    /// A card of `rows` rows whose answer starts on `answer`, as `layout`
    /// makes rows, with each part blank or not.
    fn card(rows: u32, answer: Option<(usize, bool)>, blank_question: bool) -> (Metrics, Marker) {
        let Metrics::Measured(shaped) = layout(BlockKind::Card, rows) else {
            unreachable!()
        };
        let mut shaped = Rc::try_unwrap(shaped).ok().unwrap();
        shaped.card = Some(CardRows {
            blank_question,
            answer: answer.map(|(first, blank)| AnswerRows { first, blank }),
        });
        (Metrics::Measured(Rc::new(shaped)), Marker::None)
    }

    #[test]
    fn a_table_cut_by_a_page_break_shows_its_header_again_on_the_next_sheet() {
        let table = |header| {
            let layout = crate::editor::layout::test_table(8, header, px(26.));
            (Metrics::Measured(Rc::new(layout)), Marker::None)
        };
        let frame = place(vec![table(true)]);
        assert_eq!(frame.pieces.len(), 2);
        let next = &frame.pieces[1];
        assert_eq!(next.page, 1);
        assert_eq!(
            f32::from(next.origin.y),
            236. + 26.,
            "the rows there start under the header's room"
        );
        let header = frame.header_again(next).expect("the header again");
        assert_eq!(header.rows, 0..1);
        assert_eq!(f32::from(header.origin.y), 236.);
        assert!(
            frame.header_again(&frame.pieces[0]).is_none(),
            "the first sheet shows the header itself"
        );
        let plain = place(vec![table(false)]);
        assert_eq!(f32::from(plain.pieces[1].origin.y), 236.);
        assert!(plain.header_again(&plain.pieces[1]).is_none());
    }

    #[test]
    fn a_page_break_moves_a_card_whole() {
        let frame = place(vec![paragraph(3), card(4, Some((2, false)), false)]);
        assert_eq!(
            pieces(&frame),
            vec![(0, 0, 0..3, 30.), (1, 1, 0..4, 246.)],
            "three paragraph rows leave too little of the sheet for the card, \
             so it starts at the top of the next one, 236 plus its 10 of pad"
        );
        let fits = place(vec![paragraph(1), card(3, Some((2, false)), false)]);
        assert_eq!(
            pieces(&fits),
            vec![(0, 0, 0..1, 30.), (1, 0, 0..3, 78.)],
            "a card that fits what is left of the sheet stays on it"
        );
        let after = place(vec![
            paragraph(3),
            card(3, Some((2, false)), false),
            paragraph(1),
        ]);
        assert_eq!(after.pieces[2].page, 1, "the text after it follows it");
    }

    #[test]
    fn a_card_taller_than_a_sheet_starts_at_the_top_of_one_and_goes_on() {
        let frame = place(vec![card(7, Some((5, false)), false)]);
        assert_eq!(
            pieces(&frame),
            vec![(0, 0, 0..4, 40.), (0, 1, 4..7, 236.)],
            "first in the note it leaves no empty sheet behind"
        );
        let later = place(vec![paragraph(1), card(7, Some((5, false)), false)]);
        assert_eq!(
            pieces(&later),
            vec![(0, 0, 0..1, 30.), (1, 1, 0..4, 246.), (1, 2, 4..7, 442.)],
            "after other text it starts on a sheet of its own"
        );
    }

    #[test]
    fn a_card_cut_by_a_page_break_frames_each_piece_open_at_the_cut() {
        let frame = place(vec![card(7, Some((5, false)), false)]);
        let lines = frame.card_pieces();
        let shown: Vec<(usize, Range<usize>, bool, bool, PartShown, PartShown)> = lines
            .iter()
            .map(|line| {
                (
                    line.page,
                    line.rows.clone(),
                    line.top,
                    line.bottom,
                    line.question,
                    line.answer,
                )
            })
            .collect();
        assert_eq!(
            shown,
            vec![
                (0, 0..4, true, false, PartShown::Letter, PartShown::Absent),
                (1, 4..7, false, true, PartShown::Absent, PartShown::Letter)
            ],
            "only a card taller than a sheet is cut, and each letter is on the \
             piece that holds its part's first row"
        );
        let divider = frame.card_piece(&frame.pieces[1]).unwrap().divider();
        assert_eq!(
            divider,
            Some(frame.pieces[1].origin.y + px(30.)),
            "along the top of the answer's first row"
        );
    }

    #[test]
    fn a_card_marks_the_first_row_of_each_part_and_names_an_empty_one() {
        let frame = place(vec![card(3, Some((2, true)), false)]);
        let piece = frame.card_piece(&frame.pieces[0]).unwrap();
        let top = frame.pieces[0].origin.y;
        assert_eq!(
            piece.parts,
            vec![
                PartRow {
                    part: Part::Question,
                    top,
                    blank: false
                },
                PartRow {
                    part: Part::Answer,
                    top: top + px(60.),
                    blank: true
                }
            ],
            "a question that wraps onto two rows, then an empty answer"
        );
        let frame = place(vec![card(1, None, true)]);
        let piece = frame.card_piece(&frame.pieces[0]).unwrap();
        assert_eq!(
            (
                piece.divider(),
                piece.shown(Part::Question),
                piece.shown(Part::Answer)
            ),
            (None, PartShown::Placeholder, PartShown::Absent),
            "an empty question with no answer yet has no divider and no A"
        );
        let frame = place(vec![paragraph(1)]);
        assert!(
            frame.card_piece(&frame.pieces[0]).is_none(),
            "a paragraph has no frame"
        );
    }

    #[test]
    fn an_estimate_spreads_over_sheets_and_answers_no_queries() {
        let frame = place(vec![
            paragraph(2),
            (guess(BlockKind::Paragraph, 7), Marker::None),
            paragraph(1),
        ]);
        assert_eq!(
            pieces(&frame),
            vec![
                (0, 0, 0..2, 30.),
                (1, 0, 0..3, 90.),
                (1, 1, 3..7, 236.),
                (2, 1, 0..1, 348.)
            ]
        );
        assert_eq!(frame.frontier(), Some(1));
        assert_eq!(frame.settled(), px(82.), "where the guess's space begins");
        assert_eq!(frame.caret_rect(spot(1, 0), Affinity::Downstream), None);
        assert_eq!(
            frame.hit(at(33., 100.)),
            Some((spot(0, 3), Affinity::Downstream)),
            "a point over a guess goes to the nearest measured row"
        );
        assert_eq!(frame.unmeasured_in(px(0.), px(100.)), vec![1]);
    }

    #[test]
    fn every_style_fits_on_an_a4_sheet() {
        let height = A4.size.height - A4.margin * 2.;
        for kind in [
            BlockKind::Paragraph,
            BlockKind::Heading(flumen_model::HeadingLevel::One),
            BlockKind::Heading(flumen_model::HeadingLevel::Two),
            BlockKind::Heading(flumen_model::HeadingLevel::Three),
            BlockKind::Bulleted,
            BlockKind::Numbered,
            BlockKind::Check { done: false },
            BlockKind::Code(flumen_model::CodeLang::Plain),
        ] {
            let style = BlockStyle::of(kind);
            assert!(
                style.before + style.pad * 2. + style.line_height < height,
                "{kind:?}"
            );
        }
    }

    #[test]
    fn hits_in_a_gap_go_to_the_nearer_row() {
        let frame = place(vec![paragraph(8)]);
        assert_eq!(
            frame.hit(at(5., 210.)),
            Some((spot(0, 10), Affinity::Downstream)),
            "24 below row 5, 26 above row 6"
        );
        assert_eq!(
            frame.hit(at(5., 225.)),
            Some((spot(0, 12), Affinity::Downstream))
        );
        assert_eq!(
            frame.hit(at(500., 270.)),
            Some((spot(0, 16), Affinity::Downstream)),
            "past the row end, in the right margin"
        );
    }

    #[test]
    fn carets_and_selections_cross_a_break() {
        let frame = place(vec![paragraph(8)]);
        let rect = |offset, affinity| {
            frame
                .caret_rect(spot(0, offset), affinity)
                .map(|r| (f32::from(r.0.left()), f32::from(r.0.top())))
        };
        assert_eq!(rect(12, Affinity::Downstream), Some((20., 236.)));
        assert_eq!(rect(12, Affinity::Upstream), Some((40., 160.)));
        let rects: Vec<(f32, f32, f32)> = frame
            .pieces
            .iter()
            .flat_map(|piece| frame.selection_rects(piece, spot(0, 11), spot(0, 13)))
            .map(|b| (b.left().into(), b.top().into(), b.size.width.into()))
            .collect();
        assert_eq!(
            rects,
            vec![(30., 160., 16.), (20., 236., 10.)],
            "one row on each sheet, the first reaching past its end"
        );
    }

    #[test]
    fn a_checkbox_shows_only_on_a_measured_first_piece() {
        let check = Marker::Check { done: false };
        let frame = place(vec![
            paragraph(4),
            (layout(BlockKind::Check { done: false }, 3), check),
        ]);
        assert_eq!(
            pieces(&frame),
            vec![(0, 0, 0..4, 30.), (1, 0, 0..1, 138.), (1, 1, 1..3, 236.)]
        );
        assert_eq!(frame.checkbox_at(at(30., 151.)), Some(1));
        assert_eq!(frame.checkbox_at(at(30., 249.)), None, "the second piece");
        let guessed = place(vec![(guess(BlockKind::Check { done: false }, 1), check)]);
        assert_eq!(guessed.checkbox_at(at(30., 43.)), None, "an estimate");
    }

    #[test]
    fn a_checklist_line_has_its_control_slot_after_its_last_row() {
        let check = Marker::Check { done: false };
        let frame = place(vec![
            paragraph(4),
            (layout(BlockKind::Check { done: false }, 3), check),
            (guess(BlockKind::Check { done: false }, 1), check),
        ]);
        assert_eq!(
            frame.control_lines(&view(0., 500.), Lines::Checks),
            vec![ControlLine {
                block: 1,
                bands: vec![rect(0., 138., 300., 164.), rect(0., 236., 300., 288.)],
                slot: Some(rect(288., 265., 308., 285.)),
            }],
            "the line crosses a break, and the estimate has no slot"
        );
        assert_eq!(
            frame.control_lines(&view(0., 150.), Lines::Checks),
            vec![ControlLine {
                block: 1,
                bands: vec![rect(0., 138., 300., 164.)],
                slot: None,
            }],
            "the last row is out of view"
        );
    }

    #[test]
    fn every_line_can_carry_a_control_and_a_second_slot_sits_one_step_right() {
        let check = Marker::Check { done: false };
        let frame = place(vec![
            paragraph(1),
            (layout(BlockKind::Check { done: false }, 1), check),
            (guess(BlockKind::Paragraph, 1), Marker::None),
        ]);
        let view = view(0., 500.);
        assert_eq!(
            frame.control_lines(&view, Lines::All),
            vec![
                ControlLine {
                    block: 0,
                    bands: vec![rect(0., 30., 300., 56.)],
                    slot: Some(rect(288., 33., 308., 53.)),
                },
                ControlLine {
                    block: 1,
                    bands: vec![rect(0., 60., 300., 86.)],
                    slot: Some(rect(288., 63., 308., 83.)),
                },
            ],
            "a paragraph has a slot like a checklist line's, and the estimate has none"
        );
        assert_eq!(
            frame.control_lines(&view, Lines::Checks),
            vec![ControlLine {
                block: 1,
                bands: vec![rect(0., 60., 300., 86.)],
                slot: Some(rect(288., 63., 308., 83.)),
            }]
        );
        assert_eq!(
            ControlLine::next_slot(rect(288., 63., 308., 83.), &view),
            rect(316., 63., 336., 83.),
            "the second slot is the control's side and its gap further right"
        );
    }

    #[test]
    fn a_control_slot_on_a_canvas_keeps_its_screen_size_beside_the_box() {
        let a = textbox(1, [100., -50.], 320., 1);
        let frame = place_canvas(
            placed(vec![
                (
                    layout(BlockKind::Check { done: true }, 2),
                    Marker::Check { done: true },
                ),
                paragraph(1),
            ]),
            vec![((&a).into(), 0..2)],
        );
        assert_eq!(
            frame.control_lines(&canvas_view([0., -100.], 2., 800., 600.), Lines::Checks),
            vec![ControlLine {
                block: 0,
                // From the card's left edge, 16 out from its text, to the
                // slot, its gap right of the card's right edge at 436.
                bands: vec![rect(84., -50., 450., 2.)],
                slot: Some(rect(440., -16., 450., -6.)),
            }]
        );
        assert_eq!(
            frame.control_lines(&canvas_view([1000., -100.], 2., 800., 600.), Lines::Checks),
            vec![],
            "the box is out of view"
        );
        assert_eq!(
            frame.control_lines(&canvas_view([440., -100.], 2., 800., 600.), Lines::Checks),
            vec![ControlLine {
                block: 0,
                bands: vec![rect(84., -50., 450., 2.)],
                slot: Some(rect(440., -16., 450., -6.)),
            }],
            "the card's edge is just out of view, and its slot is in it"
        );
    }

    fn stale(rows: usize) -> (Metrics, Marker) {
        let metrics = Metrics::Stale {
            style: BlockStyle::of(BlockKind::Paragraph),
            rows: NonZeroUsize::new(rows).unwrap(),
        };
        (metrics, Marker::None)
    }

    #[test]
    fn the_view_stops_where_breaks_stop_being_final() {
        let frame = place(vec![
            paragraph(14),
            (guess(BlockKind::Paragraph, 3), Marker::None),
        ]);
        assert_eq!(
            frame.settled(),
            px(494.),
            "after the third sheet's second row"
        );
        assert_eq!(frame.settle(px(600.), px(200.)), px(294.));
        assert_eq!(frame.settle(px(100.), px(200.)), px(100.), "above it");
        assert_eq!(
            frame.settle(px(600.), px(900.)),
            px(0.),
            "a view taller than the measured part starts at the top"
        );
        let edited = place(vec![paragraph(2), stale(3), paragraph(2)]);
        assert_eq!(edited.frontier(), None, "a stale block is not a guess");
        assert_eq!(edited.settled(), edited.height());
        assert_eq!(edited.stale_in(px(0.), px(100.)), vec![1]);
        assert_eq!(edited.unmeasured_in(px(0.), px(100.)), vec![1]);
    }

    fn row(block: u8, row: usize, dy: f32) -> ScrollAnchor {
        ScrollAnchor::Row {
            block: id(block),
            row,
            dy: px(dy),
        }
    }

    #[test]
    fn anchors_round_trip_in_every_piece_margin_and_gap() {
        let frame = place(vec![paragraph(14)]);
        assert_eq!(
            pieces(&frame),
            vec![(0, 0, 0..6, 30.), (0, 1, 6..12, 236.), (0, 2, 12..14, 442.)]
        );
        let cases = [
            (0., ScrollAnchor::Start, "the frame top"),
            (12., row(1, 0, -18.), "the top margin"),
            (40., row(1, 0, 10.), "the first piece"),
            (
                200.,
                row(1, 5, 40.),
                "the bottom margin, after the row above it",
            ),
            (211., row(1, 5, 51.), "the gap"),
            (300., row(1, 8, 12.), "the second piece"),
            (470., row(1, 13, 2.), "the third piece"),
        ];
        for (y, anchor, what) in cases {
            assert_eq!(frame.capture(px(y)), anchor, "{what}");
            assert_eq!(frame.resolve(anchor), Some(px(y)), "{what} round trips");
        }
    }

    #[test]
    fn an_anchor_stays_on_its_row_when_the_text_above_grows() {
        let before = place(vec![paragraph(1), paragraph(14)]);
        let anchor = before.capture(px(470.));
        assert_eq!(anchor, row(2, 11, 2.));
        let after = place(vec![paragraph(4), paragraph(14)]);
        assert_eq!(
            after.resolve(anchor),
            Some(px(548.)),
            "row 11 is now the fifth row of the third sheet"
        );
        assert_eq!(
            after.resolve(row(2, 40, 2.)),
            Some(px(650.)),
            "past the end"
        );
        assert_eq!(after.resolve(row(9, 0, 0.)), None, "a deleted block");
    }

    #[test]
    fn a_page_move_lands_on_the_row_nearest_its_target() {
        let frame = place(vec![paragraph(14)]);
        let land = |from, distance| {
            frame.landing(
                spot(0, from),
                Affinity::Downstream,
                px(10.),
                px(distance),
                0..1,
            )
        };
        assert_eq!(
            land(0, 170.),
            Landing::At(spot(0, 13), Affinity::Downstream),
            "row 0's middle is 43, so the target 213 is in the gap: 27 below row 5, 23 above row 6"
        );
        assert_eq!(
            land(0, 157.),
            Landing::At(spot(0, 11), Affinity::Downstream),
            "the target 200 is in the bottom margin, 14 below row 5"
        );
        assert_eq!(
            land(26, -206.),
            Landing::At(spot(0, 15), Affinity::Downstream),
            "from row 13 on the third sheet back to row 7 on the second"
        );
        assert_eq!(land(0, -100.), Landing::Start, "above the first row");
        assert_eq!(land(26, 500.), Landing::End, "below the last row");
    }

    #[test]
    fn a_page_move_into_a_guess_measures_it_first() {
        let guessed = place(vec![
            paragraph(2),
            (guess(BlockKind::Paragraph, 7), Marker::None),
            paragraph(1),
        ]);
        let land = |frame: &Frame, from: Spot, distance| {
            frame.landing(from, Affinity::Downstream, px(10.), px(distance), 0..3)
        };
        assert_eq!(
            land(&guessed, spot(0, 0), 200.),
            Landing::Measure(1),
            "the target 243 is on the guess's second sheet"
        );
        assert_eq!(
            land(&guessed, spot(2, 0), -211.),
            Landing::Measure(1),
            "the target 150 is nearer the guess than row 1 of block 0"
        );
        assert_eq!(
            guessed.hit(at(30., 150.)),
            Some((spot(0, 3), Affinity::Downstream)),
            "where a click there goes"
        );
        assert_eq!(
            land(&guessed, spot(1, 0), 100.),
            Landing::Measure(1),
            "a caret in a guess"
        );
        let measured = place(vec![paragraph(2), paragraph(7), paragraph(1)]);
        assert_eq!(
            land(&measured, spot(0, 0), 200.),
            Landing::At(spot(1, 7), Affinity::Downstream),
            "once measured, the target is row 3 of block 1"
        );
    }

    #[test]
    fn the_page_number_follows_the_view_centre() {
        let frame = place(vec![paragraph(14)]);
        let shown = |top: f32| frame.page_number(&view(top, 100.)).unwrap().to_string();
        assert_eq!(
            shown(0.),
            "Page 1 of 3",
            "the centre 50 is on the first sheet"
        );
        assert_eq!(shown(150.), "Page 1 of 3", "the centre 200 is still on it");
        assert_eq!(shown(160.), "Page 2 of 3", "the centre 210 is in the gap");
        assert_eq!(shown(250.), "Page 2 of 3");
        assert_eq!(
            shown(365.),
            "Page 3 of 3",
            "the centre 415 is in the second gap"
        );
        assert_eq!(shown(600.), "Page 3 of 3", "the desk below the last sheet");
        let guessed = place(vec![
            paragraph(8),
            (guess(BlockKind::Paragraph, 2), Marker::None),
        ]);
        let view = view(200., 100.);
        assert_eq!(
            guessed.page_number(&view).unwrap().to_string(),
            "Page 2",
            "no count while a block is a guess"
        );
        assert_eq!(
            place(vec![paragraph(2), stale(1)])
                .page_number(&view)
                .unwrap()
                .to_string(),
            "Page 1",
            "nor while one is stale"
        );
    }

    #[test]
    fn pages_start_at_their_first_row_once_everything_is_measured() {
        let frame = place(vec![paragraph(8), paragraph(5), paragraph(2)]);
        assert_eq!(
            pieces(&frame),
            vec![
                (0, 0, 0..6, 30.),
                (0, 1, 6..8, 236.),
                (1, 1, 0..3, 296.),
                (1, 2, 3..5, 442.),
                (2, 2, 0..2, 502.)
            ]
        );
        assert_eq!(
            frame.page_starts(),
            Some(vec![spot(0, 0), spot(0, 12), spot(1, 6)]),
            "the second and third pages start inside a block"
        );
        assert_eq!(frame.page_of(spot(0, 12), Affinity::Upstream), Some(0));
        assert_eq!(
            frame.page_of(spot(0, 12), Affinity::Downstream),
            Some(1),
            "the same offset on the row that starts the next page"
        );
        assert_eq!(frame.page_of(spot(2, 4), Affinity::Downstream), Some(2));
        let guessed = place(vec![
            paragraph(8),
            (guess(BlockKind::Paragraph, 2), Marker::None),
        ]);
        assert_eq!(guessed.page_starts(), None);
    }

    fn origin(frame: &Frame, spot: InkSpot) -> Option<(usize, f32, f32)> {
        frame.ink_origin(spot).map(|o| match o.on {
            InkOn::Sheet(page) => (page, o.at.0.x.into(), o.at.0.y.into()),
            on => panic!("ink on Pages sits on a sheet, not {on:?}"),
        })
    }

    fn bulleted(rows: u32) -> (Metrics, Marker) {
        (layout(BlockKind::Bulleted, rows), Marker::Bullet(0))
    }

    #[test]
    fn ink_origins_follow_the_piece_that_holds_their_row() {
        let frame = place(vec![paragraph(4), bulleted(3)]);
        assert_eq!(
            pieces(&frame),
            vec![(0, 0, 0..4, 30.), (1, 0, 0..1, 138.), (1, 1, 1..3, 236.)]
        );
        assert_eq!(
            origin(&frame, InkSpot::Text(spot(1, 3))),
            Some((1, 58., 236.)),
            "row 1 of the bullet is on the second sheet: 20 margin, 28 inset, 10 into the row"
        );
        assert_eq!(
            origin(&frame, InkSpot::Text(spot(1, 2))),
            Some((1, 48., 236.)),
            "a row's first character, where the row before wraps"
        );
        assert_eq!(
            origin(&frame, InkSpot::Text(spot(1, 1))),
            Some((0, 58., 138.)),
            "the first piece"
        );
        assert_eq!(
            origin(&frame, InkSpot::Margin(spot(1, 5))),
            Some((1, 20., 262.)),
            "the text area's left edge, beside the row holding byte 5"
        );
        let guessed = place(vec![
            paragraph(2),
            (guess(BlockKind::Paragraph, 2), Marker::None),
            paragraph(1),
        ]);
        assert_eq!(origin(&guessed, InkSpot::Text(spot(1, 0))), None, "a guess");
        assert_eq!(
            origin(&guessed, InkSpot::Text(spot(2, 0))),
            None,
            "a measured block below the frontier"
        );
    }

    /// M19a: the first sheet sits 12 below the pane's top, and its text
    /// leaves room above it for the note's name, so at 100% the first line
    /// is 114 below the pane, 150 down a window under the 36 px title bar.
    /// The name's row ends `HEAD_GAP` above the text. Later sheets keep
    /// their usual margin.
    #[test]
    fn the_first_sheet_leaves_room_for_the_name() {
        let frame = Surface::a4_named(true).place(placed(vec![paragraph(1), paragraph(60)]));
        let first = frame.first_line().expect("a first line");
        assert_eq!(first.0.y, px(12. + 76. + 26. + 28.));
        // With no tags the details line sits right under the name.
        let (head, width) = frame.head().expect("a head on sheets");
        assert_eq!(head.0.y + HEAD_ROW + DETAILS_ROOM + HEAD_GAP, first.0.y);
        assert!(head.0.y > px(12.), "the name stays on the sheet");
        assert_eq!(head.0.x, px(76.));
        assert_eq!(width, px(794. - 76. * 2.));
        let second = frame
            .pieces
            .iter()
            .find(|piece| piece.page == 1)
            .expect("a second sheet");
        assert_eq!(second.origin.y, px(12. + 1123. + 24. + 76.));
        // A note named after its first line has no heading, so no room:
        // its faint "Untitled" sits in the top margin.
        let unnamed = a4(vec![paragraph(1), paragraph(60)]);
        let first = unnamed.first_line().expect("a first line");
        assert_eq!(first.0.y, px(12. + 76.));
        let (head, _) = unnamed.head().expect("a head on sheets");
        assert!(head.0.y > px(12.), "the button stays on the sheet");

        // Tags on a note push the first line down by TAGS_ROOM, for one row
        // of tags, with the details line under them.
        let tagged = Surface::a4_headed(true, 1).place(placed(vec![paragraph(1)]));
        let tagged_first = tagged.first_line().expect("a first line");
        let (tagged_head, _) = tagged.head().expect("a head on sheets");
        assert_eq!(tagged_first.0.y, px(12. + 76. + 26. + 28. + 28.));
        assert_eq!(
            tagged_head.0.y + HEAD_ROW + HEAD_GAP + TAGS_ROOM + DETAILS_ROOM,
            tagged_first.0.y
        );
        assert_eq!(
            Some(tagged_head),
            frame.head().map(|(head, _)| head),
            "the name stays put"
        );

        // Tags that wrap to a second line push it down one more line, and
        // the name stays put.
        let wrapped = Surface::a4_headed(true, 2).place(placed(vec![paragraph(1)]));
        let wrapped_first = wrapped.first_line().expect("a first line");
        assert_eq!(wrapped_first.0.y, px(12. + 76. + 26. + 28. + 29. + 28.));
        assert_eq!(wrapped.head().expect("a head").0.0.y, tagged_head.0.y);

        // A first heading that says the title is spare: it takes no room,
        // shows nothing, and no click or key lands in it.
        let heading = layout(BlockKind::Heading(flumen_model::HeadingLevel::One), 1);
        let mut blocks = placed(vec![(heading, Marker::None), paragraph(2), paragraph(1)]);
        blocks[0].spare = true;
        let hidden = Surface::a4_named(true).place(blocks);
        let shown = Surface::a4_named(true).place(placed(vec![paragraph(2), paragraph(1)]));
        let origins = |frame: &Frame, skip: usize| -> Vec<f32> {
            frame.pieces[skip..]
                .iter()
                .map(|p| p.origin.y.into())
                .collect()
        };
        assert_eq!(origins(&hidden, 1), origins(&shown, 0), "no room");
        assert_eq!(hidden.head(), shown.head());
        let (spot, _) = hidden.hit(hidden.head().expect("a head").0).expect("a hit");
        assert_eq!(spot.block, 1, "a click over the head lands below it");
        assert!(
            hidden
                .visible(px(0.), px(2000.))
                .all(|piece| piece.block != 0)
        );
        let up = hidden.landing(spot, Affinity::Downstream, px(0.), px(-40.), 0..3);
        assert_eq!(
            up,
            Landing::Start,
            "Up from the first line goes to the start"
        );

        // A note with no name keeps its head: no details line.
        let unnamed_tagged = Surface::a4_headed(false, 1).place(placed(vec![paragraph(1)]));
        let first = unnamed_tagged.first_line().expect("a first line");
        assert_eq!(first.0.y, px(12. + 76. + 28.));
        let (head, _) = unnamed_tagged.head().expect("a head on sheets");
        assert_eq!(head.0.y + HEAD_ROW + HEAD_GAP + TAGS_ROOM, first.0.y);
    }

    #[test]
    fn an_image_never_grows_past_the_first_sheet_under_a_name() {
        let unnamed = Surface::a4().room().height.expect("a height");
        assert_eq!(unnamed, px(1123. - 76. * 2.));
        let named = Surface::a4_named(true).room().height.expect("a height");
        assert_eq!(named, unnamed - HEAD_ROOM - DETAILS_ROOM);
        let tagged = Surface::a4_headed(true, 1).room().height.expect("a height");
        assert!(tagged < named, "tags take room on the first sheet too");
    }

    fn a4(blocks: Vec<(Metrics, Marker)>) -> Frame {
        Surface::a4().place(
            blocks
                .into_iter()
                .enumerate()
                .map(|(ix, (metrics, marker))| Placed {
                    id: id(ix as u8 + 1),
                    metrics,
                    marker,
                    spare: false,
                })
                .collect(),
        )
    }

    fn picture(width: u32, height: u32, own: Option<u16>, room: Room) -> (Metrics, Marker) {
        use crate::editor::layout::tests;
        let fit = own.map_or(flumen_model::ImageFit::Box, tests::own);
        let block = tests::picture(width, height, fit);
        let layout = super::super::layout::image(&block, room).unwrap();
        (Metrics::Measured(Rc::new(layout)), Marker::None)
    }

    #[test]
    fn an_image_too_tall_for_the_rest_of_a_sheet_moves_whole_to_the_next() {
        let room = Surface::a4().room();
        assert_eq!(room.width, px(642.));
        assert_eq!(room.height, Some(px(971.)), "the A4 text area");
        let frame = a4(vec![
            paragraph(30),
            picture(300, 1200, Some(300), room),
            paragraph(1),
        ]);
        assert_eq!(
            pieces(&frame),
            vec![(0, 0, 0..30, 88.), (1, 1, 0..1, 1235.), (2, 2, 0..1, 2382.)],
            "the image starts the second sheet with no space before and fills its text area"
        );
        assert!(frame.measured(), "an image is never a guess");
        assert_eq!(frame.frontier(), None);
        let images = frame.image_pieces();
        assert_eq!(images.len(), 1);
        assert_eq!((images[0].block, images[0].on), (1, 1));
        assert_eq!(images[0].at, [76., 76.], "the sheet's text corner");
        assert_eq!(
            [images[0].bounds.size.width, images[0].bounds.size.height],
            [px(242.75), px(971.)]
        );
    }

    #[test]
    fn ink_over_an_image_follows_it_from_its_top_left() {
        let room = Surface::a4().room();
        let frame = a4(vec![paragraph(1), picture(640, 480, Some(320), room)]);
        assert_eq!(pieces(&frame), vec![(0, 0, 0..1, 88.), (1, 0, 0..1, 122.)]);
        assert_eq!(
            frame.anchor_ink(0, rect(180., 230., 220., 270.)),
            Some(InkSpot::Text(spot(1, 0))),
            "over the image, which is 320 wide from x 76"
        );
        assert_eq!(
            frame.anchor_ink(0, rect(380., 360., 390., 370.)),
            Some(InkSpot::Text(spot(1, 0))),
            "near its bottom-right corner"
        );
        assert_eq!(
            frame.anchor_ink(0, rect(500., 230., 520., 270.)),
            Some(InkSpot::Margin(spot(1, 0))),
            "right of the image is off it"
        );
        assert_eq!(
            origin(&frame, InkSpot::Text(spot(1, 0))),
            Some((0, 76., 122.)),
            "the image's top-left"
        );
        let moved = a4(vec![paragraph(33), picture(640, 480, Some(320), room)]);
        assert_eq!(
            origin(&moved, InkSpot::Text(spot(1, 0))),
            Some((1, 76., 1235.)),
            "it follows the image to the next sheet"
        );
    }

    #[test]
    fn the_caret_on_an_image_picks_it_and_its_handle_is_a_corner_square_in_screen_pixels() {
        let room = Surface::a4().room();
        let frame = a4(vec![paragraph(1), picture(640, 480, Some(320), room)]);
        let image = spot(1, 0);
        assert_eq!(
            frame
                .picked_image(image)
                .map(|r| (r.origin().coords(), r.width(), r.height())),
            Some(([76., 122.], px(320.), px(240.)))
        );
        assert_eq!(frame.picked_image(spot(0, 0)), None, "a caret in text");
        let view = |zoom| ViewMap {
            viewport: Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.))),
            zoom,
            text_zoom: zoom,
            across: Across::Left(px(0.)),
            top: px(0.),
        };
        let corner = (396., 362.);
        let on = |x: f32, y: f32, zoom| frame.image_handle_at(at(x, y), image, &view(zoom));
        assert!(on(corner.0, corner.1, 1.), "the corner");
        assert!(on(corner.0 + 8., corner.1 - 8., 1.), "8 px out at zoom 1");
        assert!(!on(corner.0 + 9., corner.1, 1.), "9 px out");
        assert!(
            on(corner.0 + 16., corner.1, 0.5),
            "16 units is 8 px at half zoom"
        );
        assert!(
            !frame.image_handle_at(at(corner.0, corner.1), spot(0, 0), &view(1.)),
            "only a picked image has a handle"
        );
    }

    #[test]
    fn a_selection_tints_an_image_it_covers_whole() {
        let room = Surface::a4().room();
        let frame = a4(vec![
            paragraph(1),
            picture(640, 480, Some(320), room),
            paragraph(1),
        ]);
        let image = frame.pieces_of(1).next().unwrap().clone();
        let tint = |start, end| frame.selection_rects(&image, start, end);
        let whole = vec![Bounds::new(
            point(px(76.), px(122.)),
            size(px(320.), px(240.)),
        )];
        assert_eq!(tint(spot(0, 0), spot(2, 0)), whole, "over it");
        assert_eq!(tint(spot(1, 0), spot(2, 0)), whole, "from it");
        assert!(
            tint(spot(0, 0), spot(1, 0)).is_empty(),
            "a range ending on it"
        );

        let frame = a4(vec![paragraph(1), picture(640, 480, Some(320), room)]);
        let last = frame.pieces_of(1).next().unwrap().clone();
        assert_eq!(
            frame.selection_rects(&last, spot(0, 0), spot(1, 0)),
            whole,
            "a range to the document's end covers a last image"
        );
        assert!(
            frame
                .selection_rects(&last, spot(1, 0), spot(1, 0))
                .is_empty(),
            "the caret on it is its pick"
        );
    }

    #[test]
    fn ink_on_a_canvas_follows_the_image_box_under_it() {
        let image = picture(640, 480, None, box_room(px(200.), BoxText::default()));
        let frame = place_canvas(
            placed(vec![paragraph(1), image]),
            vec![
                (Shown::from(&textbox(1, [0., 0.], 320., 1)), 0..1),
                (Shown::from(&textbox(2, [100., 100.], 200., 2)), 1..2),
            ],
        );
        assert_eq!(
            frame.boxes()[1].bounds,
            Bounds::new(point(px(100.), px(100.)), size(px(200.), px(150.))),
            "a box as tall as its image at its width"
        );
        assert_eq!(
            frame.anchor_on_canvas(rect(250., 200., 260., 210.)),
            Some(InkSpot::Text(spot(1, 0)))
        );
        assert_eq!(
            frame
                .ink_origin(InkSpot::Text(spot(1, 0)))
                .map(|o| (o.on, o.at)),
            Some((InkOn::Box(1), PagePoint(point(px(100.), px(100.)))))
        );
        assert_eq!(frame.image_pieces()[0].at, [100., 100.], "canvas units");
    }

    #[test]
    fn an_image_box_is_grip_with_a_corner_handle_and_never_text() {
        let image = picture(640, 480, None, box_room(px(200.), BoxText::default()));
        let frame = place_canvas(
            placed(vec![paragraph(1), image]),
            vec![
                (Shown::from(&textbox(1, [0., 0.], 320., 1)), 0..1),
                (Shown::from(&textbox(2, [100., 100.], 200., 2)), 1..2),
            ],
        );
        assert!(!frame.boxes()[0].image && frame.boxes()[1].image);
        let at_100 = canvas_view([0., 0.], 1., 800., 600.);
        let part = |x, y| frame.part_at(at(x, y), &at_100);
        let corner = |left, top| Some((1, BoxPart::Handle(Handle::Corner { left, top })));
        assert_eq!(part(300., 250.), corner(false, false));
        assert_eq!(
            part(308., 242.),
            corner(false, false),
            "8 px either way of the corner at 300,250"
        );
        assert_eq!(
            part(100., 100.),
            corner(true, true),
            "every corner resizes it"
        );
        assert_eq!(part(300., 100.), corner(false, true));
        assert_eq!(part(100., 250.), corner(true, false));
        assert_eq!(part(309., 250.), None);
        assert_eq!(
            part(299., 200.),
            Some((1, BoxPart::Grip)),
            "its right edge away from the corner moves it"
        );
        assert_eq!(
            part(150., 120.),
            Some((1, BoxPart::Grip)),
            "its body moves it"
        );
        assert_eq!(part(150., 95.), None, "no grip band above it");
        let at_25 = canvas_view([0., 0.], 0.25, 800., 600.);
        assert_eq!(
            frame.part_at(at(332., 282.), &at_25),
            corner(false, false),
            "at 25%, below the bars, the 8 px reach 32 units"
        );
        assert_eq!(
            Handle::Corner {
                left: true,
                top: false
            }
            .widths(),
            16.0..=1600.0
        );
        assert_eq!(Handle::Edge { left: true }.widths(), 80.0..=1600.0);
    }

    #[test]
    fn a_sheet_lists_its_rows_with_their_line_boxes() {
        let frame = place(vec![paragraph(4), bulleted(3)]);
        let rows = |page| -> Vec<(Spot, [f32; 4])> {
            frame
                .sheet_rows(page)
                .map(|(piece, layout, row, b)| {
                    let start = spot(piece.block, layout.rows()[row].bytes.start);
                    let line = [b.left(), b.top(), b.size.width, b.size.height];
                    (start, line.map(f32::from))
                })
                .collect()
        };
        assert_eq!(
            rows(1),
            vec![
                (spot(1, 2), [48., 236., 20., 26.]),
                (spot(1, 4), [48., 262., 20., 26.])
            ]
        );
        assert_eq!(
            rows(0).len(),
            5,
            "four paragraph rows and the bullet's first"
        );
        assert_eq!(rows(0)[4], (spot(1, 0), [48., 138., 20., 26.]));
        assert_eq!(frame.sheet_at(at(100., 300.)), Some(1));
        assert_eq!(frame.sheet_at(at(100., 210.)), None, "the gap");
        assert_eq!(frame.sheet_at(at(-1., 100.)), None, "the desk left of it");
        assert_eq!(frame.pages_in(&view(200., 100.)), 0..2);
        assert_eq!(frame.blocks_on(1..2), 1..2);
        assert_eq!(frame.blocks_on(0..2), 0..2);
        assert_eq!(
            [at(100., 300.), at(100., 210.)].map(|p| frame.drawable_at(p)),
            [Some(Drawable::Sheet(1)), None],
            "a stroke starts only on a sheet"
        );
        assert_eq!(
            frame.ink_in_view(&view(200., 100.)),
            InkInView::Sheets(0..2)
        );
    }

    fn view(top: f32, height: f32) -> ViewMap {
        ViewMap {
            viewport: Bounds::new(point(px(0.), px(0.)), size(px(300.), px(height))),
            zoom: 1.,
            text_zoom: 1.,
            across: Across::Centred(px(300.)),
            top: px(top),
        }
    }

    fn rect(left: f32, top: f32, right: f32, bottom: f32) -> PageRect {
        PageRect(Bounds::from_corners(
            point(px(left), px(top)),
            point(px(right), px(bottom)),
        ))
    }

    #[test]
    fn a_stroke_over_text_follows_the_character_at_its_centre() {
        let frame = place(vec![paragraph(8)]);
        assert_eq!(
            frame.anchor_ink(0, rect(22., 35., 38., 50.)),
            Some(InkSpot::Text(spot(0, 1))),
            "the centre 30, 42.5 is 10 into row 0"
        );
        assert_eq!(
            frame.anchor_ink(0, rect(35., 35., 45., 50.)),
            Some(InkSpot::Text(spot(0, 1))),
            "nearest the wrapping row's end, which is the next row's first character"
        );
        assert_eq!(
            frame.anchor_ink(1, rect(25., 240., 60., 300.)),
            Some(InkSpot::Text(spot(0, 16))),
            "the centre 42.5, 270 is past the end of row 7, which ends the text"
        );
        assert_eq!(
            frame.anchor_ink(0, rect(30., 43., 30., 43.)),
            Some(InkSpot::Text(spot(0, 1))),
            "a dot"
        );
    }

    #[test]
    fn a_stroke_off_the_text_follows_the_nearest_row() {
        let frame = place(vec![paragraph(8)]);
        assert_eq!(
            frame.anchor_ink(0, rect(2., 60., 15., 70.)),
            Some(InkSpot::Margin(spot(0, 2))),
            "the left margin beside row 1"
        );
        assert_eq!(
            frame.anchor_ink(0, rect(50., 90., 80., 100.)),
            Some(InkSpot::Margin(spot(0, 4))),
            "blank space right of the text, centre 95 on row 2"
        );
        assert_eq!(
            frame.anchor_ink(0, rect(2., 190., 15., 200.)),
            Some(InkSpot::Margin(spot(0, 10))),
            "the bottom margin goes to the sheet's last row, not the next sheet's first"
        );
        let two = place(vec![paragraph(1), paragraph(1)]);
        assert_eq!(
            pieces(&two),
            vec![(0, 0, 0..1, 30.), (1, 0, 0..1, 64.)],
            "8 before the second paragraph"
        );
        assert_eq!(
            two.anchor_ink(0, rect(2., 55., 12., 65.)),
            Some(InkSpot::Margin(spot(0, 0))),
            "the centre 60 is 4 from both rows, and a tie goes up"
        );
        assert_eq!(
            two.anchor_ink(0, rect(2., 56., 12., 66.)),
            Some(InkSpot::Margin(spot(1, 0))),
            "the centre 61 is nearer the second"
        );
        let guessed = place(vec![
            paragraph(2),
            (guess(BlockKind::Paragraph, 9), Marker::None),
        ]);
        assert_eq!(
            guessed.anchor_ink(1, rect(2., 240., 12., 250.)),
            Some(InkSpot::Margin(spot(0, 2))),
            "a sheet with no measured rows uses the last measured row"
        );
    }

    #[test]
    fn the_view_fits_the_sheet_and_maps_both_ways() {
        let surface = Surface::a4();
        let wide = surface.view(Bounds::new(
            point(px(100.), px(50.)),
            size(px(1000.), px(600.)),
        ));
        assert_eq!(wide.zoom, 1., "never above full size");
        assert_eq!(
            wide.to_page(point(px(279.), px(50.))),
            at(76., 0.),
            "centred"
        );
        let view = surface
            .view(Bounds::new(
                point(px(504.), px(100.)),
                size(px(486.), px(540.)),
            ))
            .at(px(1000.));
        assert_eq!(view.zoom, 0.55, "454 / 794 is 0.572, down to 22/40");
        let rect = PageRect(Bounds::new(
            point(px(76.), px(1100.)),
            size(px(200.), px(26.)),
        ));
        let screen = view.to_screen(rect);
        let round = |v: Pixels| (f32::from(v) * 100.).round() / 100.;
        assert_eq!(
            [
                screen.left(),
                screen.top(),
                screen.size.width,
                screen.size.height
            ]
            .map(round),
            [570.45, 155., 110., 14.3],
            "the sheet's left edge is at 528.65"
        );
        let back = view.to_page(screen.origin).0;
        assert_eq!([back.x, back.y].map(round), [76., 1100.]);
        assert_eq!(view.page_length(px(55.)), px(100.));
        assert_eq!(
            view.reveal(PageRect(Bounds::new(
                point(px(76.), px(2000.)),
                size(px(1.), px(26.))
            ))),
            px(2026.) + px(24. / 0.55) - px(540. / 0.55),
            "a caret below the view comes in with 24 screen px to spare"
        );
    }

    #[test]
    fn a_narrow_pane_keeps_the_sheets_zoom_and_scrolls_sideways() {
        let surface = Surface::a4();
        let wide = Bounds::new(point(px(0.), px(0.)), size(px(1200.), px(600.)));
        let narrow = Bounds::new(point(px(600.), px(0.)), size(px(500.), px(600.)));
        let full = surface.view_at(wide, 1., px(300.));
        assert_eq!(full.zoom(), 1.);
        assert_eq!(full.left_edge(), None, "a sheet that fits sits centred");
        let half = surface.view_at(narrow, 1., px(0.));
        assert_eq!(half.zoom(), 1., "the zoom stays, never a smaller copy");
        assert_eq!(half.left_edge(), Some(px(0.)));
        assert_eq!(
            half.to_window(PagePoint(point(px(76.), px(0.)))).x,
            px(676.)
        );
        let far = surface.view_at(narrow, 1., px(5000.));
        assert_eq!(
            far.left_edge(),
            Some(px(794. + 16. - 500.)),
            "held to the desk"
        );
        let near = surface.view_at(narrow, 1., px(-500.));
        assert_eq!(near.left_edge(), Some(px(-16.)));
        let caret = PageRect(Bounds::new(
            point(px(700.), px(100.)),
            size(px(1.5), px(20.)),
        ));
        assert_eq!(
            half.reveal_left(caret),
            Some(px(701.5 + 24. - 500.)),
            "a caret off the right comes in with 24 px to spare"
        );
        assert_eq!(full.reveal_left(caret), None);
    }

    #[test]
    fn a_note_page_zoom_steps_and_opens_at_the_fit() {
        assert_eq!(step_page_zoom(1., 1), 1.1);
        assert_eq!(step_page_zoom(1., -1), 0.9);
        assert_eq!(step_page_zoom(0.95, 1), 1.);
        assert_eq!(step_page_zoom(0.95, -1), 0.9);
        assert_eq!(step_page_zoom(2.5, 1), 2.5);
        assert_eq!(step_page_zoom(0.5, -1), 0.5);
        assert_eq!(clamp_page_zoom(f32::NAN), 1.);
        assert_eq!(fit_zoom(px(1228.)), 1.);
        assert_eq!(
            fit_zoom(px(806.)),
            0.95,
            "774 / 794 is 0.975, down to 38/40"
        );
    }

    #[test]
    fn a_narrow_pane_shows_a_note_page_at_fit_width_and_keeps_its_own_zoom() {
        // 614 - 32 is 582, and 582 / 794 is 0.733, down to 29/40.
        assert_eq!(shown_page_zoom(1.1, true, px(614.)), (0.725, true));
        assert_eq!(
            shown_page_zoom(1.1, true, px(1228.)),
            (1.1, false),
            "a sheet that fits keeps the note's zoom"
        );
        assert_eq!(
            shown_page_zoom(1.1, false, px(614.)),
            (1.1, false),
            "zoomed by hand, it scrolls sideways"
        );
        assert_eq!(
            shown_page_zoom(0.5, true, px(614.)),
            (0.5, false),
            "fit width never zooms in"
        );
        // 397 + 32 is exactly 429: the sheet fits with its desk.
        assert_eq!(shown_page_zoom(0.5, true, px(429.)), (0.5, false));
        assert_eq!(shown_page_zoom(0.5, true, px(428.)), (0.475, true));
        assert_eq!(
            shown_page_zoom(1., true, px(10.)),
            (1. / ZOOM_STEPS, true),
            "a sliver of a pane stops at the least zoom"
        );
        let (zoom, _) = shown_page_zoom(2.5, true, px(900.));
        let view = Surface::a4().view_at(
            Bounds::new(point(px(0.), px(0.)), size(px(900.), px(600.))),
            zoom,
            px(0.),
        );
        assert!(
            view.left_edge().is_none(),
            "at fit width the whole sheet shows, centred, with no sideways scroll"
        );
    }

    fn textbox(n: u8, origin: [f32; 2], width: f32, seq: u64) -> TextBox {
        TextBox::from_stored(
            BoxId::from_bytes(&[n; 16]).unwrap(),
            flumen_model::SpaceId::from_bytes(&[9; 16]).unwrap(),
            origin,
            width,
            seq,
        )
        .unwrap()
    }

    fn placed(blocks: Vec<(Metrics, Marker)>) -> Vec<Placed> {
        blocks
            .into_iter()
            .enumerate()
            .map(|(ix, (metrics, marker))| Placed {
                id: id(ix as u8 + 1),
                metrics,
                marker,
                spare: false,
            })
            .collect()
    }

    /// Box 1, the newer, at (100, -50) and 320 wide holds a two-row
    /// paragraph and a three-row code block. Box 2 at (-400, 300) and 200
    /// wide holds a one-row paragraph.
    fn two_boxes() -> Frame {
        let (a, b) = (
            textbox(1, [100., -50.], 320., 2),
            textbox(2, [-400., 300.], 200., 1),
        );
        place_canvas(
            placed(vec![
                paragraph(2),
                (
                    layout(BlockKind::Code(flumen_model::CodeLang::Plain), 3),
                    Marker::None,
                ),
                paragraph(1),
            ]),
            vec![((&a).into(), 0..2), ((&b).into(), 2..3)],
        )
    }

    fn canvas_view(corner: [f32; 2], zoom: f32, width: f32, height: f32) -> ViewMap {
        CanvasView {
            corner: point(px(corner[0]), px(corner[1])),
            zoom,
        }
        .map(Bounds::new(
            point(px(0.), px(0.)),
            size(px(width), px(height)),
        ))
    }

    /// The face `side` of a two-row card whose answer is its second row, as
    /// `CardFaces::shown` places it.
    fn face(side: flumen_model::Side) -> Metrics {
        let (Metrics::Measured(full), _) = card(2, Some((1, false)), false) else {
            unreachable!()
        };
        Metrics::Measured(Rc::new(full.box_face(side).unwrap()))
    }

    fn question() -> Metrics {
        face(flumen_model::Side::Question)
    }

    /// A block of a box, and whether it is spare.
    type Held = (Metrics, bool);

    /// `bounds` with a card's padding around them.
    fn card_outline(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
        let [x, y] = flumen_model::CARD_PAD.map(px);
        Bounds::new(
            point(bounds.left() - x, bounds.top() - y),
            size(bounds.size.width + x * 2., bounds.size.height + y * 2.),
        )
    }

    /// One box at (100, 50), 320 wide, holding `blocks`, each with whether
    /// it is spare.
    fn one_box(blocks: Vec<Held>) -> Frame {
        let textbox = textbox(1, [100., 50.], 320., 1);
        let count = blocks.len();
        let placed = blocks
            .into_iter()
            .enumerate()
            .map(|(ix, (metrics, spare))| Placed {
                id: id(ix as u8 + 1),
                metrics,
                marker: Marker::None,
                spare,
            })
            .collect();
        place_canvas(placed, vec![((&textbox).into(), 0..count)])
    }

    #[test]
    fn a_box_holding_only_a_card_is_its_frame_on_both_faces() {
        let sides = [flumen_model::Side::Question, flumen_model::Side::Answer];
        let heights: Vec<f32> = sides
            .into_iter()
            .map(|side| {
                let frame = one_box(vec![(face(side), false)]);
                let column = &frame.boxes()[0];
                assert!(column.lone_card, "{side:?}: the box is the card");
                assert_eq!(
                    frame.card_frames(0),
                    vec![column.bounds],
                    "{side:?}: the card's frame is the box"
                );
                assert_eq!(
                    column.outline(),
                    column.bounds,
                    "{side:?}: so is its outline"
                );
                column.bounds.size.height.into()
            })
            .collect();
        assert_eq!(heights[0], heights[1], "both faces are as tall");
        assert_eq!(heights[0], 30. * 3. + 20., "three face rows and the pad");
    }

    #[test]
    fn a_spare_line_after_a_card_takes_no_room() {
        let lone = one_box(vec![(question(), false)]);
        let card = lone.boxes()[0].bounds;
        let frame = one_box(vec![
            (question(), false),
            (layout(BlockKind::Paragraph, 1), true),
        ]);
        let column = &frame.boxes()[0];
        assert_eq!(column.bounds, card, "the box ends at the card's bottom");
        assert!(column.lone_card, "and is the card");
        assert_eq!(column.spare, 1..2);
        assert_eq!(column.blocks, 0..2, "the line is still the box's");
        assert_eq!(frame.card_frames(0), vec![card]);
        let view = canvas_view([0., 0.], 1., 800., 600.);
        let [top, right, bottom, left] = frame.connector_spots(0, &view).map(|(_, at)| at.0);
        assert_eq!(bottom.y, card.bottom() + CONNECTOR_OTHER);
        assert_eq!(top.y, card.top() - CONNECTOR_TOP);
        assert_eq!((left.y, right.y), (card.center().y, card.center().y));
        let low = PagePoint(point(px(200.), card.bottom() - px(2.)));
        assert_eq!(
            frame.hit(low).map(|(at, _)| at.block),
            Some(0),
            "a click on the card's bottom edge lands on the card, not the line"
        );
        let below = PagePoint(point(px(200.), card.bottom() + px(10.)));
        assert_eq!(frame.box_at(below), None, "and below it is empty canvas");
        assert!(
            frame
                .control_lines(&view, Lines::All)
                .iter()
                .all(|line| line.block != 1),
            "the line shows no control"
        );

        let held = one_box(vec![
            (question(), false),
            (layout(BlockKind::Paragraph, 1), false),
        ]);
        let column = &held.boxes()[0];
        assert_eq!(
            f32::from(column.bounds.size.height),
            f32::from(card.size.height) + 8. + 26.,
            "a line the caret is in counts, with the space above it"
        );
        assert!(!column.lone_card);
        assert_eq!(column.spare, 2..2);
        assert_eq!(
            column.outline(),
            card_outline(column.bounds),
            "a card pads its text"
        );
    }

    #[test]
    fn a_card_and_text_in_a_box_both_count() {
        let card = f32::from(
            one_box(vec![(question(), false)]).boxes()[0]
                .bounds
                .size
                .height,
        );
        let line = || layout(BlockKind::Paragraph, 1);
        let cases: [(Vec<Held>, f32, &str); 4] = [
            (
                vec![
                    (question(), false),
                    (layout(BlockKind::Paragraph, 2), false),
                ],
                card + 8. + 52.,
                "text after the card",
            ),
            (
                vec![(line(), false), (question(), false)],
                26. + 12. + card,
                "text before the card",
            ),
            (
                vec![(question(), false), (line(), false), (line(), true)],
                card + 2. * (8. + 26.),
                "a spare line after text, not after the card",
            ),
            (
                vec![(question(), false), (line(), true), (line(), false)],
                card + 2. * (8. + 26.),
                "a spare line with a held line after it",
            ),
        ];
        for (blocks, height, what) in cases {
            let frame = one_box(blocks);
            let column = &frame.boxes()[0];
            assert_eq!(f32::from(column.bounds.size.height), height, "{what}");
            assert!(!column.lone_card, "{what}");
            assert!(column.spare.is_empty(), "{what}");
            assert_eq!(column.outline(), card_outline(column.bounds), "{what}");
        }
        let alone = one_box(vec![(line(), true)]);
        assert_eq!(
            f32::from(alone.boxes()[0].bounds.size.height),
            26.,
            "a box's first block always counts"
        );
    }

    #[test]
    fn a_box_stays_in_reach_out_to_its_handles_and_no_further() {
        let frame = one_box(vec![(question(), false)]);
        let b = frame.boxes()[0].bounds;
        let id = frame.boxes()[0].id;
        let top = f32::from(CONNECTOR_TOP + CONNECTOR_REACH);
        let right = f32::from(CONNECTOR_RIGHT + CONNECTOR_REACH);
        let other = f32::from(CONNECTOR_OTHER + CONNECTOR_REACH);
        for zoom in [1., 2.] {
            let view = canvas_view([0., 0.], zoom, 1600., 1200.);
            // `dx` and `dy` screen pixels from `from`.
            let at = |from: Point<Pixels>, dx: f32, dy: f32| {
                PagePoint(point(from.x + px(dx / zoom), from.y + px(dy / zoom)))
            };
            let reach = |at: PagePoint| frame.connector_reach(at, &view, id);
            let (top_left, top_right) = (b.origin, point(b.right(), b.top()));
            let bottom_left = point(b.left(), b.bottom());
            let cases = [
                (
                    at(top_left, 20., -(top - 1.)),
                    true,
                    "above, off the handle",
                ),
                (
                    at(top_left, 20., -(top + 1.)),
                    false,
                    "past the top handle's reach",
                ),
                (at(top_right, right - 1., 6.), true, "right, off the handle"),
                (
                    at(top_right, right + 1., 6.),
                    false,
                    "past the right handle's reach",
                ),
                (at(bottom_left, -(other - 1.), -6.), true, "left"),
                (
                    at(bottom_left, -(other + 1.), -6.),
                    false,
                    "past the left handle's reach",
                ),
                (at(bottom_left, 20., other - 1.), true, "below"),
                (
                    at(bottom_left, 20., other + 1.),
                    false,
                    "past the bottom handle's reach",
                ),
            ];
            for (point, inside, what) in cases {
                assert_eq!(reach(point).is_some(), inside, "at {zoom}x, {what}");
            }
            for (side, spot) in frame.connector_spots(0, &view) {
                assert!(
                    reach(spot).is_some(),
                    "at {zoom}x the {side:?} handle is in reach"
                );
            }
        }
    }

    #[test]
    fn a_box_stacks_its_blocks_at_its_origin_and_its_width() {
        let frame = two_boxes();
        let pieces: Vec<(usize, usize, Range<usize>, [f32; 2])> = frame
            .pieces
            .iter()
            .map(|p| {
                (
                    p.block,
                    p.page,
                    p.rows.clone(),
                    [p.origin.x, p.origin.y].map(f32::from),
                )
            })
            .collect();
        assert_eq!(
            pieces,
            vec![
                (0, 0, 0..2, [100., -50.]),
                (1, 0, 0..3, [100., 32.]),
                (2, 1, 0..1, [-400., 300.]),
            ],
            "the paragraph ends at 2, then 8 before and 22 pad; the second box starts fresh"
        );
        let bounds: Vec<[f32; 4]> = frame
            .boxes()
            .iter()
            .map(|b| {
                let b = b.bounds;
                [b.left(), b.top(), b.size.width, b.size.height].map(f32::from)
            })
            .collect();
        assert_eq!(
            bounds,
            vec![[100., -50., 320., 170.], [-400., 300., 200., 26.]],
            "three code rows of 22 and 22 pad below end the first box at 120"
        );
        let (panel, first, last) = frame.panel(&frame.pieces[1]).unwrap();
        assert_eq!(
            (
                [panel.top(), panel.size.width, panel.size.height].map(f32::from),
                first,
                last
            ),
            ([10., 320., 110.], true, true),
            "a code panel is as wide as its box"
        );
        assert!(frame.measured() && frame.boxes().iter().all(|b| b.measured));
    }

    #[test]
    fn a_view_shows_the_boxes_its_bounds_meet_newer_on_top() {
        let frame = two_boxes();
        assert_eq!(
            frame.boxes_in(&canvas_view([0., 0.], 1., 300., 200.)),
            vec![0]
        );
        assert_eq!(
            frame.boxes_in(&canvas_view([-500., 250.], 1., 300., 200.)),
            vec![1],
            "x -500 to -200 and y 250 to 450 hold only the second box"
        );
        assert_eq!(
            frame.boxes_in(&canvas_view([-500., -60.], 0.25, 300., 200.)),
            vec![1, 0],
            "at 25% the view spans 1200 by 800 units and holds both, older first"
        );
        assert_eq!(
            frame.boxes_in(&canvas_view([600., 0.], 1., 300., 200.)),
            Vec::<usize>::new()
        );
    }

    #[test]
    fn a_point_hits_only_the_box_under_it() {
        // Plain boxes are hit by their text, as every box was before cards.
        let plain = |textbox: TextBox| textbox.with_frame(BoxFrame::Plain);
        let (a, b) = (
            plain(textbox(1, [0., 0.], 200., 1)),
            plain(textbox(2, [150., 10.], 200., 2)),
        );
        let frame = place_canvas(
            placed(vec![paragraph(2), paragraph(1)]),
            vec![((&a).into(), 0..1), ((&b).into(), 1..2)],
        );
        assert_eq!(frame.box_at(at(100., 5.)), Some(0));
        assert_eq!(
            frame.box_at(at(160., 20.)),
            Some(1),
            "the newer box is on top"
        );
        assert_eq!(
            frame.box_at(at(160., 45.)),
            Some(0),
            "below the newer box's one row"
        );
        assert_eq!(frame.box_at(at(400., 5.)), None);
        assert_eq!(
            frame.hit(at(50., 31.)),
            Some((spot(0, 4), Affinity::Downstream)),
            "row 1 of the first box, past its last stop"
        );
        assert_eq!(
            frame.hit(at(152., 20.)),
            Some((spot(1, 0), Affinity::Downstream)),
            "the newer box's first character, not the older box's row under it"
        );
        assert_eq!(frame.hit(at(400., 5.)), None, "empty canvas hits nothing");
        assert_eq!(
            frame.hit_in(at(160., 20.), 0..1),
            Some((spot(0, 2), Affinity::Upstream)),
            "a drag that started in the older box keeps to its rows, here the end of its first"
        );
    }

    #[test]
    fn a_box_on_a_pdf_or_a_shapes_label_paints_plain_as_before() {
        let a = textbox(1, [0., 0.], 200., 1);
        for (layout, label, card) in [
            (flumen_model::Layout::Canvas, false, true),
            (flumen_model::Layout::Pdf, false, false),
            (flumen_model::Layout::Canvas, true, false),
        ] {
            let shown = shown_on((&a).into(), layout, label);
            let frame = place_canvas(placed(vec![paragraph(1)]), vec![(shown, 0..1)]);
            let column = &frame.boxes()[0];
            assert_eq!(column.card(), card, "{layout:?}, label {label}");
            if !card {
                assert_eq!(
                    column.outline(),
                    column.bounds.dilate(px(4.)),
                    "the thin outline"
                );
                assert_eq!(column.touch(), column.bounds, "touched by its text");
            }
        }
    }

    #[test]
    fn a_card_is_pressed_moved_and_joined_by_its_frame() {
        let a = textbox(1, [0., 0.], 200., 1);
        let frame = place_canvas(placed(vec![paragraph(1)]), vec![((&a).into(), 0..1)]);
        let column = &frame.boxes()[0];
        assert!(column.card(), "a box is a card");
        assert_eq!(
            PageRect(column.touch()),
            rect(-16., -20., 216., 46.),
            "16 at the sides, 20 above and below, for its grip"
        );
        let view = canvas_view([-100., -100.], 1., 800., 600.);
        let part = |x, y| frame.part_at(at(x, y), &view);
        let right = Some((0, BoxPart::Handle(Handle::Edge { left: false })));
        assert_eq!(part(215., 13.), right, "the handle sits on the card's edge");
        assert_eq!(part(220., 13.), right, "and reaches 5 px past it");
        assert_eq!(part(222., 13.), None);
        assert_eq!(
            part(205., 13.),
            Some((0, BoxPart::Grip)),
            "the padding moves the card"
        );
        assert_eq!(part(100., -8.), Some((0, BoxPart::Grip)));
        assert_eq!(part(100., 13.), Some((0, BoxPart::Text)));
        assert_eq!(
            frame.box_at(at(100., -18.)),
            Some(0),
            "a press in the padding is on the box"
        );
        assert_eq!(frame.box_at(at(100., -22.)), None);
        let [top, right, ..] = frame.connector_spots(0, &view).map(|(_, at)| at.0);
        assert_eq!(
            top.y,
            px(-20.) - CONNECTOR_TOP,
            "the dots sit outside the card"
        );
        assert_eq!(right.x, px(216.) + CONNECTOR_RIGHT);
        assert_eq!(
            frame
                .drop_target(at(100., -10.), &view, None)
                .map(|(_, side)| side),
            Some(BoxSide::Top),
            "a line dropped on the padding lands on the box"
        );
    }

    #[test]
    fn a_box_is_as_tall_as_its_text_or_its_least_height_when_that_is_taller() {
        let tall = textbox(1, [0., 0.], 200., 1).with_min_height(Some(120.));
        let short = textbox(2, [300., 0.], 200., 2).with_min_height(Some(10.));
        let frame = place_canvas(
            placed(vec![paragraph(1), paragraph(1)]),
            vec![((&tall).into(), 0..1), ((&short).into(), 1..2)],
        );
        let [a, b] = [&frame.boxes()[0], &frame.boxes()[1]];
        assert_eq!(a.bounds.size.height, px(120.), "the least height holds");
        assert!(a.text_height < px(120.), "its text alone is one row");
        assert_eq!(b.bounds.size.height, b.text_height, "its text is taller");
        assert_eq!(
            a.outline().size.height,
            px(120. + flumen_model::CARD_PAD[1] * 2.),
            "the frame pads the least height as it pads the text"
        );
    }

    #[test]
    fn a_press_finds_the_top_box_handle_grip_or_text_at_any_zoom() {
        // Plain boxes keep the thin outline and the handles boxes had
        // before cards.
        let plain = |textbox: TextBox| textbox.with_frame(BoxFrame::Plain);
        let (a, b) = (
            plain(textbox(1, [0., 0.], 200., 1)),
            plain(textbox(2, [150., 10.], 200., 2)),
        );
        let frame = place_canvas(
            placed(vec![paragraph(2), paragraph(1)]),
            vec![((&a).into(), 0..1), ((&b).into(), 1..2)],
        );
        let at_100 = canvas_view([0., 0.], 1., 800., 600.);
        let part = |x, y| frame.part_at(at(x, y), &at_100);
        let right = Some((0, BoxPart::Handle(Handle::Edge { left: false })));
        assert_eq!(
            part(199., 40.),
            right,
            "2 px inside x 200, 5 px past the outline at 204"
        );
        assert_eq!(part(209., 40.), right);
        assert_eq!(part(210., 40.), None);
        assert_eq!(
            part(197., 40.),
            Some((0, BoxPart::Text)),
            "the end of a row"
        );
        assert_eq!(
            part(-4., 40.),
            Some((0, BoxPart::Handle(Handle::Edge { left: true }))),
            "the left edge resizes too"
        );
        assert_eq!(
            part(3., 40.),
            Some((0, BoxPart::Text)),
            "the start of a row"
        );
        assert_eq!(
            part(200., 20.),
            Some((1, BoxPart::Text)),
            "the newer box's text covers the older box's handle"
        );
        assert_eq!(
            part(250., 7.),
            Some((1, BoxPart::Grip)),
            "the margin above its text, 4 units"
        );
        assert_eq!(part(100., -3.), Some((0, BoxPart::Grip)));
        assert_eq!(part(100., -5.), None, "no grip band above it");
        assert_eq!(part(100., 45.), Some((0, BoxPart::Text)));
        let at_50 = canvas_view([0., 0.], 0.5, 800., 600.);
        assert_eq!(
            frame.part_at(at(-13., 26.), &at_50),
            Some((0, BoxPart::Handle(Handle::Edge { left: true }))),
            "at 50% the 5 px reach 10 units past the outline at -4"
        );
        // A text box's corners, where its handles paint, size it both ways.
        let o = frame.boxes()[0].outline();
        let (r, b) = (f32::from(o.right()), f32::from(o.bottom()));
        assert_eq!(
            part(r - 3., b + 2.),
            Some((
                0,
                BoxPart::Handle(Handle::Size {
                    left: false,
                    top: false
                })
            )),
            "the bottom-right corner"
        );
        assert_eq!(
            part(-5., -2.),
            Some((
                0,
                BoxPart::Handle(Handle::Size {
                    left: true,
                    top: true
                })
            )),
            "the top-left corner"
        );
        assert_eq!(frame.box_of(1), Some(1));
        assert_eq!(
            frame.group_bounds(|_| true, []),
            Some(rect(-8., -8., 358., 60.)),
            "both boxes' bounds and 8 units around"
        );
        assert_eq!(
            frame.group_bounds(|id| id == a.id(), []),
            Some(rect(-8., -8., 208., 60.))
        );
        assert_eq!(
            frame.group_bounds(|id| id == a.id(), [rect(500., -20., 510., 5.)]),
            Some(rect(-8., -28., 518., 60.)),
            "and a stroke's bounds far right of it"
        );
        assert_eq!(frame.group_bounds(|_| false, []), None);
        let marquee = rect(-1., -1., 201., 53.);
        assert!(marquee.holds(frame.boxes()[0].bounds));
        assert!(
            !marquee.holds(frame.boxes()[1].bounds),
            "the newer box reaches x 350"
        );
    }

    #[test]
    fn a_page_move_on_a_canvas_stays_in_its_box() {
        let frame = two_boxes();
        let land = |distance, blocks| {
            frame.landing(
                spot(0, 0),
                Affinity::Downstream,
                px(10.),
                px(distance),
                blocks,
            )
        };
        assert_eq!(
            land(400., 0..2),
            Landing::End,
            "the target 363 is below the box's last row, which ends at 84"
        );
        assert_eq!(land(-100., 0..2), Landing::Start);
        assert_eq!(
            land(350., 0..3),
            Landing::At(spot(2, 1), Affinity::Downstream),
            "with every block in reach the target 313 lands on the other box's row at y 300"
        );
    }

    #[test]
    fn a_canvas_has_no_sheets_and_draws_anywhere() {
        let frame = two_boxes();
        let view = canvas_view([0., 0.], 1., 300., 200.);
        assert_eq!(frame.sheet_at(at(150., 0.)), None);
        assert_eq!(frame.pages_in(&view), 0..0);
        assert_eq!(frame.blocks_on(frame.pages_in(&view)), 0..0);
        assert_eq!(frame.page_number(&view), None);
        assert_eq!(frame.page_starts(), None);
        assert_eq!(frame.page_of(spot(0, 0), Affinity::Downstream), None);
        assert_eq!(frame.sheet_point(0, 1., 1.), None);
        assert_eq!(frame.ink_origin(InkSpot::Margin(spot(0, 0))), None);
        assert_eq!(
            frame.ink_origin(InkSpot::Text(spot(0, 3))),
            Some(InkOrigin {
                on: InkOn::Box(0),
                at: at(110., -24.)
            }),
            "text ink resolves in its box"
        );
        assert_eq!(
            frame.ink_origin(InkSpot::Canvas(at(-3000., 7.5))),
            Some(InkOrigin {
                on: InkOn::Canvas,
                at: at(-3000., 7.5)
            }),
            "canvas ink stays where it is"
        );
        assert_eq!(frame.drawable_at(at(-3000., 7.5)), Some(Drawable::Canvas));
        assert_eq!(
            frame.ink_in_view(&view),
            InkInView::Bounds(rect(0., 0., 300., 200.))
        );
    }

    #[test]
    fn a_stroke_on_a_canvas_follows_the_text_of_the_top_box_it_touches() {
        let (older, newer) = (
            textbox(1, [0., 0.], 200., 1),
            textbox(2, [5., 10.], 200., 2),
        );
        let frame = place_canvas(
            placed(vec![paragraph(2), paragraph(1)]),
            vec![((&older).into(), 0..1), ((&newer).into(), 1..2)],
        );
        assert_eq!(
            frame.anchor_on_canvas(rect(11., 15., 13., 20.)),
            Some(InkSpot::Text(spot(1, 1))),
            "both boxes' first rows meet it, the newer box wins, and x 12 is 7 into its row, \
             nearest byte 1 at 10"
        );
        assert_eq!(
            frame.anchor_on_canvas(rect(1., 45., 3., 50.)),
            Some(InkSpot::Text(spot(0, 2))),
            "below the newer box's only row, which ends at y 36, only the older box's second \
             row is there, and it starts at byte 2"
        );
        assert_eq!(
            frame.anchor_on_canvas(rect(19., 1., 21., 3.)),
            Some(InkSpot::Text(spot(0, 1))),
            "above the newer box, at the end of the older box's first row, which wraps, so \
             its end at x 20 doesn't count"
        );
        assert_eq!(
            frame.anchor_on_canvas(rect(40., 2., 60., 8.)),
            None,
            "right of every row's text is blank canvas, inside a box or not"
        );
        assert_eq!(frame.anchor_on_canvas(rect(-90., -90., -80., -80.)), None);
    }

    #[test]
    fn a_canvas_opens_where_it_was_left_on_a_zoom_step() {
        let viewport = Bounds::new(point(px(10.), px(50.)), size(px(800.), px(600.)));
        let new = CanvasView::open(None).map(viewport);
        assert_eq!(new.to_page(point(px(10.), px(50.))), at(-40., -40.));
        assert_eq!(
            new.to_window(at(0., 0.)),
            point(px(50.), px(90.)),
            "the origin 40 px in from the corner"
        );
        assert_eq!((new.zoom(), new.text_zoom), (1., 1.));
        let saved = CanvasView::open(Viewport::new([120.5, -3000.], 1.25));
        assert_eq!(
            (saved.corner, saved.zoom),
            (point(px(120.5), px(-3000.)), 2f32.powf(3. / 8.)),
            "1.25 is 2.58 eighths of a doubling, so step 3"
        );
        let mut far = CanvasView::open(Viewport::new([5e6, -5e6], 0.01));
        assert_eq!(
            (far.corner, far.zoom),
            (point(px(1e6), px(-1e6)), 2f32.powf(-26. / 8.)),
            "the edge and the first step above 10%"
        );
        far.clamp(viewport);
        assert_eq!(
            far.corner,
            point(px(1e6 - 800. / 2f32.powf(-26. / 8.)), px(-1e6)),
            "placed in a viewport, its right edge at the canvas edge"
        );
        let mut wide = CanvasView::open(Viewport::new([1e6 - 2000., 0.], 1.));
        wide.clamp(viewport);
        assert_eq!(wide.corner.x, px(1e6 - 2000.), "it fits 800 px");
        wide.clamp(Bounds::new(
            point(px(0.), px(0.)),
            size(px(2400.), px(600.)),
        ));
        assert_eq!(
            wide.corner.x,
            px(1e6 - 2400.),
            "and moves in as the window widens"
        );
        let view = canvas_view([-1000., 250.], 0.5, 400., 300.);
        assert_eq!(view.to_page(point(px(100.), px(30.))), at(-800., 310.));
        assert_eq!(view.to_window(at(-800., 310.)), point(px(100.), px(30.)));
    }

    fn near(a: PagePoint) -> [f32; 2] {
        [a.0.x, a.0.y].map(|v| (f32::from(v) * 1000.).round() / 1000.)
    }

    #[test]
    fn a_canvas_pans_by_window_pixels_and_stops_at_its_edge() {
        let viewport = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.)));
        let mut view = CanvasView {
            corner: point(px(0.), px(0.)),
            zoom: 0.5,
        };
        view.pan(point(px(-100.), px(30.)), viewport);
        assert_eq!(
            view.corner,
            point(px(200.), px(-60.)),
            "a drag 100 px left at 50% shows what was 200 units to the right"
        );
        view.pan(point(px(-1e7), px(1e7)), viewport);
        assert_eq!(
            view.corner,
            point(px(1e6 - 1600.), px(-1e6)),
            "the view, 1600 units wide at 50%, stops at the right and top edges"
        );
    }

    #[test]
    fn a_canvas_pans_just_enough_to_show_a_caret() {
        let viewport = Bounds::new(point(px(0.), px(0.)), size(px(400.), px(300.)));
        let mut view = CanvasView::open(Viewport::new([0., 0.], 0.5));
        let caret =
            |x: f32, y: f32| PageRect(Bounds::new(point(px(x), px(y)), size(px(1.5), px(26.))));
        view.reveal(caret(100., 100.), viewport);
        assert_eq!(
            near(view.map(viewport).to_page(viewport.origin)),
            [0., 0.],
            "already in view"
        );
        view.reveal(caret(900., 700.), viewport);
        assert_eq!(
            near(view.map(viewport).to_page(viewport.origin)),
            [149.5, 174.],
            "the view spans 800 by 600 at 50%, so the caret's right edge at 901.5 and bottom at 726 \
             need 48 units of margin past them"
        );
        view.reveal(caret(-300., 300.), viewport);
        assert_eq!(
            near(view.map(viewport).to_page(viewport.origin)),
            [-348., 174.],
            "a caret to the left moves only x"
        );
    }

    #[test]
    fn a_zoom_step_keeps_the_point_under_the_pointer() {
        let viewport = Bounds::new(point(px(20.), px(40.)), size(px(800.), px(600.)));
        let pointer = point(px(320.), px(240.));
        let mut view = CanvasView::open(None);
        assert_eq!(near(view.map(viewport).to_page(pointer)), [260., 160.]);
        view.step(1, pointer, viewport);
        assert_eq!(view.zoom, 2f32.powf(1. / 8.));
        assert_eq!(near(view.map(viewport).to_page(pointer)), [260., 160.]);
        view.step(-9, pointer, viewport);
        assert_eq!(view.zoom, 0.5, "eight steps down from 100% halve it");
        assert_eq!(near(view.map(viewport).to_page(pointer)), [260., 160.]);
        view.step(100, pointer, viewport);
        assert_eq!(view.zoom, 4., "the last step is 400%");
        view.step(-100, pointer, viewport);
        assert_eq!(view.zoom, 2f32.powf(-26. / 8.), "the first step is 10.5%");
        assert_eq!(near(view.map(viewport).to_page(pointer)), [260., 160.]);
    }

    #[test]
    fn a_pinch_zooms_freely_and_snaps_to_the_nearest_step_when_it_ends() {
        let viewport = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.)));
        let centre = point(px(400.), px(100.));
        let mut view = CanvasView::open(None);
        view.scale(1.1, centre, viewport);
        view.scale(1.1, centre, viewport);
        let pinched = view.map(viewport);
        assert_eq!(
            ((pinched.zoom * 1e4).round(), pinched.text_zoom),
            (12100., 2f32.powf(2. / 8.)),
            "glyphs paint at the step nearest 121%, which is 2.2 eighths of a doubling"
        );
        assert_eq!(near(pinched.to_page(centre)), [360., 60.]);
        view.snap(centre, viewport);
        assert_eq!(view.zoom, 2f32.powf(2. / 8.));
        assert_eq!(near(view.map(viewport).to_page(centre)), [360., 60.]);
        view.scale(100., centre, viewport);
        assert_eq!(view.zoom, 4.);
    }
}
