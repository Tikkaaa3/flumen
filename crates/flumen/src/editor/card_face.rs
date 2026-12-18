//! A flashcard's face. A card shows its face wherever the caret is not
//! writing in it: its question, and after a flip its answer. A click flips
//! a face, a double-click or `Enter` writes in it again, and `Space` flips
//! the one the caret is on.
//!
//! All of this is what the editor shows, never what the note holds. Flipping
//! writes nothing and adds no undo step, and a flipped card shows its
//! question again once the note is closed.

use crate::i18n::{tr, trc, tx};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use flumen_model::{
    Block, BlockId, BlockKind, CardParts, Document, Edit, Image, InsertBy, MarkSet, Point as Caret,
    Selection, Side, image_token,
};
use gpui::{
    App, Bounds, Context, Corners, CursorStyle, Edges, Hsla, KeyDownEvent, MouseDownEvent, Pixels,
    Point, Window, fill, point, px, size,
};

use super::layout::{Affinity, BlockLayout, BlockStyle, FaceRows};
use super::motion::Dir;
use super::painter::{self, Ink, Place};
use super::pointer::Pointer;
use super::surface::{
    CARD_LETTER_X, Frame, Metrics, PANEL_RADIUS, PagePoint, Text, ViewMap, label, letter_ink,
    paint_label,
};
use super::{DocumentEditor, connect, icons};
use crate::motion;
use crate::report::{CardFaceLine, PageReport};
use crate::theme::Theme;

/// How long a flip takes on screen.
const FLIP: Duration = motion::CARD_FLIP;
/// How far a press may move, in window pixels, and still be a click.
const CLICK_SLOP: f32 = 4.;

pub const NO_QUESTION: &str = tx("No question yet");
pub const NO_ANSWER: &str = tx("No answer yet");
pub const SHOW_ANSWER: &str = tx("Show answer");
pub const HIDE_ANSWER: &str = tx("Show question");
/// A page card's strip: its name, as in the design.
pub const FLASHCARD: &str = tx("Flashcard");
/// How much shorter a page card's strip is than its header row, which
/// leaves a little room above the side's text.
const HEADER_GAP: Pixels = px(6.);
/// A page card's corners, as in the design's flashcard.
pub(super) const PAGE_CARD_RADIUS: Pixels = px(10.);

/// What the open note's cards show. It holds no text.
#[derive(Default)]
pub struct CardFaces {
    /// The card being written in, which shows its editable form.
    editing: Option<BlockId>,
    /// The cards showing their answer.
    flipped: HashSet<BlockId>,
    /// The face the caret was last seen on, which tells an edit that lands
    /// in a card from one that only happens while a face is picked.
    on_face: Option<BlockId>,
    /// The face a press went down on, and where. Its release flips it.
    pressed: Option<(BlockId, Point<Pixels>)>,
    /// The flip on screen, and when it started.
    flip: Option<(BlockId, Instant)>,
    /// Counts every change to what a frame shows, so a kept canvas frame
    /// knows it is out of date.
    generation: u64,
    /// The last face made for each card, kept while its layout and side
    /// stay the same.
    made: RefCell<HashMap<BlockId, Made>>,
}

struct Made {
    full: Rc<BlockLayout>,
    side: Side,
    face: Rc<BlockLayout>,
}

impl CardFaces {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Whether `id` is a card showing its face.
    fn is_face(&self, doc: &Document, id: BlockId) -> bool {
        self.editing != Some(id) && is_card(doc, id)
    }

    fn side(&self, id: BlockId) -> Side {
        match self.flipped.contains(&id) {
            true => Side::Answer,
            false => Side::Question,
        }
    }

    /// Writing in a card shows its question side again when it is done.
    fn write_in(&mut self, id: BlockId) {
        if self.editing != Some(id) {
            self.editing = Some(id);
            self.flipped.remove(&id);
            self.generation += 1;
        }
    }

    fn flip(&mut self, id: BlockId, animate: bool) {
        if !self.flipped.remove(&id) {
            self.flipped.insert(id);
        }
        self.flip = animate.then(|| (id, Instant::now()));
        self.generation += 1;
    }

    /// Stops writing once neither end of the selection is in the card, and
    /// notes the face the caret is on.
    pub fn sync(&mut self, doc: &Document, selection: Option<Selection>) {
        if let Some(id) = self.editing {
            let inside = selection.is_some_and(|s| s.anchor.block == id || s.head.block == id);
            if !inside || !is_card(doc, id) {
                self.editing = None;
                self.generation += 1;
            }
        }
        self.on_face = selection
            .filter(|selection| selection.is_caret())
            .map(|selection| selection.head.block)
            .filter(|id| self.is_face(doc, *id));
        if self.flipped.iter().any(|id| !is_card(doc, *id)) {
            self.flipped.retain(|id| is_card(doc, *id));
        }
        self.made.borrow_mut().retain(|id, _| is_card(doc, *id));
    }

    /// An edit landed. A caret it put in a card from outside that card is
    /// writing there: `?? `, the card button, or an undo that goes back to
    /// a card. An edit made while a face stays picked, such as a stroke,
    /// leaves the face showing.
    pub fn landed(&mut self, doc: &Document, selection: Option<Selection>) {
        let head = selection.map(|selection| selection.head.block);
        if let Some(id) = head.filter(|id| is_card(doc, *id))
            && self.on_face != Some(id)
        {
            self.write_in(id);
        }
        self.sync(doc, selection);
    }

    /// What a block shows: a card's face, or `metrics` as they are. A card
    /// that isn't measured yet is placed by its estimate until it is.
    pub fn shown(&self, block: &Block, metrics: Metrics) -> Metrics {
        let id = block.id();
        let Metrics::Measured(full) = &metrics else {
            return metrics;
        };
        if block.kind() != BlockKind::Card || self.editing == Some(id) {
            return metrics;
        }
        let side = self.side(id);
        let mut made = self.made.borrow_mut();
        if let Some(kept) = made.get(&id)
            && kept.side == side
            && Rc::ptr_eq(&kept.full, full)
        {
            return Metrics::Measured(kept.face.clone());
        }
        // A card shows as in the design on a page and in a box alike; in a
        // box both sides take the longer one's rows, so the box stays put.
        let face = match block.textbox() {
            None => full.page_face(side),
            Some(_) => full.box_face(side),
        };
        let Some(face) = face else {
            return metrics;
        };
        let face = Rc::new(face);
        let kept = Made {
            full: full.clone(),
            side,
            face: face.clone(),
        };
        made.insert(id, kept);
        Metrics::Measured(face)
    }

    /// A selection takes a face whole, since only one side of it shows, so
    /// it never starts or ends inside text that can't be seen.
    pub fn snap(&self, doc: &Document, selection: Selection) -> Selection {
        if selection.is_caret() {
            return selection;
        }
        let forward = doc
            .range(selection.anchor, selection.head)
            .is_none_or(|range| range.start() == selection.anchor);
        let edge = |at: Caret, end: bool| match doc.block(at.block) {
            Some(block) if self.is_face(doc, at.block) => Caret {
                block: at.block,
                offset: if end { block.text().len() as u32 } else { 0 },
            },
            _ => at,
        };
        Selection {
            anchor: edge(selection.anchor, !forward),
            head: edge(selection.head, forward),
        }
    }

    /// Where an arrow key goes from a face: past it, as one stop, to the
    /// next block of the same box. `None` when `head` isn't on a face.
    pub fn step(&self, doc: &Document, head: Caret, dir: Dir) -> Option<Caret> {
        if !self.is_face(doc, head.block) {
            return None;
        }
        let ix = doc.index_of(head.block)?;
        let block = doc.get(ix)?;
        let near = match dir {
            Dir::Back => ix.checked_sub(1).and_then(|before| doc.get(before)),
            Dir::Forward => doc.get(ix + 1),
        }
        .filter(|near| near.textbox() == block.textbox());
        Some(match (dir, near) {
            (Dir::Back, Some(near)) => Caret {
                block: near.id(),
                offset: super::motion::shown_len(near),
            },
            (Dir::Forward, Some(near)) => Caret {
                block: near.id(),
                offset: 0,
            },
            (Dir::Back, None) => Caret {
                block: head.block,
                offset: 0,
            },
            (Dir::Forward, None) => Caret {
                block: head.block,
                offset: block.text().len() as u32,
            },
        })
    }

    /// What a screen reader reads for a block: a face's side, or the text.
    pub fn spoken(&self, block: &Block) -> String {
        if block.kind() == BlockKind::Divider {
            return tr("Divider").to_owned();
        }
        if let Some(callout) = block.kind().callout() {
            return super::callout::spoken(callout, block.text());
        }
        if block.kind() != BlockKind::Card || self.editing == Some(block.id()) {
            return block.text().to_owned();
        }
        spoken(block.text(), self.side(block.id()))
    }

    /// How far the flip on screen has gone, from 0 to 1.
    pub fn flipping(&self, now: Instant) -> Option<(BlockId, f32)> {
        let (id, started) = self.flip?;
        let done = now.saturating_duration_since(started).as_secs_f32() / FLIP.as_secs_f32();
        (done < 1.).then_some((id, done))
    }

    /// Ends a flip that has run its time. Whether one is still running.
    pub fn animating(&mut self) -> bool {
        if self.flipping(Instant::now()).is_none() {
            self.flip = None;
        }
        self.flip.is_some()
    }

    /// A press that moved away is no longer a click.
    pub fn pointer_moved(&mut self, at: Point<Pixels>) {
        if let Some((_, down)) = self.pressed
            && (f32::from(at.x - down.x).abs() > CLICK_SLOP
                || f32::from(at.y - down.y).abs() > CLICK_SLOP)
        {
            self.pressed = None;
        }
    }
}

fn is_card(doc: &Document, id: BlockId) -> bool {
    doc.block(id)
        .is_some_and(|block| block.kind() == BlockKind::Card)
}

/// The words a screen reader reads for a card's `side`.
fn spoken(text: &str, side: Side) -> String {
    if flumen_model::has_clozes(text) {
        let active = flumen_model::cloze_indices(text)
            .into_iter()
            .next()
            .unwrap_or(1);
        let marks = flumen_model::Marks::plain(text.len() as u32);
        let face = flumen_model::render_cloze_card(text, &marks, active, side == Side::Answer);
        return match (side, face.extra) {
            (Side::Answer, Some((extra, _))) => format!("{}\n{}", face.main.text, extra),
            _ => face.main.text,
        };
    }
    let part = |range: std::ops::Range<u32>| &text[range.start as usize..range.end as usize];
    let parts = CardParts::of(text);
    let question = part(parts.question);
    let question = if question.is_empty() {
        tr(NO_QUESTION)
    } else {
        question
    };
    match side {
        Side::Question => question.to_owned(),
        Side::Answer => {
            let answer = parts.answer.map_or("", part);
            let answer = if answer.is_empty() {
                tr(NO_ANSWER)
            } else {
                answer
            };
            trf!(
                "{question}\nAnswer: {answer}",
                question = question,
                answer = answer
            )
        }
    }
}

/// A card's face on one piece, in page units.
pub struct FacePiece {
    pub frame: Bounds<Pixels>,
    /// The piece holds the card's own top or bottom edge, not a page break.
    pub top: bool,
    pub bottom: bool,
    pub rows: FaceRows,
    /// Where the side's text starts, when that row is on this piece; on a
    /// page, the question's.
    pub text_top: Option<Pixels>,
    /// On a page, the band that shows or hides the answer, across the face.
    pub band: Option<Bounds<Pixels>>,
    /// On a page, the strip across the card's top, while the piece holds
    /// it, with the card's name and its `×`.
    pub header: Option<Bounds<Pixels>>,
    /// On a page, the `×` in the strip that removes the card.
    pub close: Option<Bounds<Pixels>>,
}

/// A page card's strip in a frame `frame`, for a header row `row` tall,
/// and its `×`.
pub fn page_header(frame: Bounds<Pixels>, row: Pixels) -> (Bounds<Pixels>, Bounds<Pixels>) {
    let strip = Bounds::new(frame.origin, size(frame.size.width, row - HEADER_GAP));
    let side = strip.size.height;
    let close = Bounds::new(point(strip.right() - side, strip.top()), size(side, side));
    (strip, close)
}

/// The frame while it turns: it narrows to a line and opens again.
pub fn turning(frame: Bounds<Pixels>, done: f32) -> Bounds<Pixels> {
    let open = motion::card_flip_scale(done);
    let height = frame.size.height * open;
    Bounds::new(
        point(frame.left(), frame.center().y - height / 2.),
        size(frame.size.width, height),
    )
}

/// How much of a face's text shows at `done` of a flip: none until it has
/// turned edge-on, then fading in.
pub fn text_shows(done: f32) -> f32 {
    motion::card_flip_text_alpha(done)
}

/// A face's frame, with the letter of its side and the words for an empty
/// side. The answer side wears the accent, so the two sides can be told
/// apart at a glance. `done` is how far a flip on screen has gone.
#[expect(clippy::too_many_arguments, reason = "what one face paints with")]
pub fn paint_face(
    face: &FacePiece,
    style: &BlockStyle,
    edge: Hsla,
    text: Text,
    done: Option<f32>,
    picked: bool,
    on_canvas: bool,
    view: &ViewMap,
    theme: &Theme,
    window: &mut Window,
) {
    // A page's face shows the question, the band, and below it the answer.
    let paged = face.rows.band.is_some();
    if paged {
        // On a note space the card is raised as the boxes are; on a page
        // it is the page's own paper.
        let paper = if on_canvas { theme.raised } else { theme.sheet };
        return paint_page_face(face, style, text, done, picked, paper, view, theme, window);
    }
    let answer = face.rows.side == Side::Answer && !paged;
    let frame = done.map_or(face.frame, |done| turning(face.frame, done));
    let radius = PANEL_RADIUS * view.zoom();
    let round = |own: bool| if own { radius } else { px(0.) };
    let line = |own: bool| if own { px(1.) } else { px(0.) };
    let border = if answer {
        theme.accent.opacity(0.6)
    } else {
        theme.border
    };
    window.paint_quad(
        fill(view.rect(frame), theme.card)
            .corner_radii(Corners {
                top_left: round(face.top),
                top_right: round(face.top),
                bottom_right: round(face.bottom),
                bottom_left: round(face.bottom),
            })
            .border_widths(Edges {
                top: line(face.top),
                right: px(1.),
                bottom: line(face.bottom),
                left: px(1.),
            })
            .border_color(border),
    );
    super::surface::paint_card_edge(frame, face.top, face.bottom, edge, view, window);
    let shows = done.map_or(1., text_shows);
    let Some(top) = face.text_top.filter(|_| shows > 0. && text == Text::Glyphs) else {
        return;
    };
    let place = |x: Pixels| Place {
        origin: view.point(point(x, top)),
        line_height: style.line_height,
        zoom: view.zoom(),
        text_zoom: view.text_zoom(),
    };
    let color = match answer {
        true => theme.accent.opacity(shows),
        false => theme.muted.opacity(shows),
    };
    let ink = Ink {
        text: color,
        strike: color,
        underline: None,
        links: &[],
        struck: &[],
        strikes: &[],
        colors: &[],
    };
    let letter_size = super::surface::card_letter_size(style);
    let letter = label(
        if answer {
            trc("card letter", "A")
        } else {
            trc("card letter", "Q")
        }
        .into(),
        letter_size,
        window,
    );
    painter::text(
        &letter_ink(&letter, style),
        letter_size,
        place(face.frame.left() + CARD_LETTER_X * style.scale),
        &ink,
        window,
    );
    if face.rows.blank {
        let words = if answer {
            tr(NO_ANSWER)
        } else {
            tr(NO_QUESTION)
        };
        let words = label(words.into(), style.font_size, window);
        paint_label(
            &words,
            style.font_size,
            place(face.frame.left() + style.inset),
            theme.muted.opacity(shows),
            window,
        );
    }
}

/// A card on a page, as in the design: a card with a hairline edge and a
/// small "Flashcard" caption with its icon and the `×` that removes it
/// across its top, then the side showing, in its text's weight, then a
/// dashed line and "Show answer", or after a flip "Show question", as a
/// quiet button. The card the caret is on wears the accent's line and a
/// soft ring of it.
#[expect(clippy::too_many_arguments, reason = "what one face paints with")]
fn paint_page_face(
    face: &FacePiece,
    style: &BlockStyle,
    text: Text,
    done: Option<f32>,
    picked: bool,
    paper: Hsla,
    view: &ViewMap,
    theme: &Theme,
    window: &mut Window,
) {
    let frame = done.map_or(face.frame, |done| turning(face.frame, done));
    let radius = PAGE_CARD_RADIUS * view.zoom();
    let round = |own: bool| if own { radius } else { px(0.) };
    let line = |own: bool| if own { px(1.) } else { px(0.) };
    if picked && done.is_none() {
        let ring = px(3.);
        let shown = view.rect(frame);
        let grow = |own: bool| if own { ring } else { px(0.) };
        let outer = Bounds::from_corners(
            point(shown.left() - ring, shown.top() - grow(face.top)),
            point(shown.right() + ring, shown.bottom() + grow(face.bottom)),
        );
        let wide = |own: bool| if own { radius + ring } else { px(0.) };
        window.paint_quad(fill(outer, page_tint(theme)).corner_radii(Corners {
            top_left: wide(face.top),
            top_right: wide(face.top),
            bottom_right: wide(face.bottom),
            bottom_left: wide(face.bottom),
        }));
    }
    window.paint_quad(
        fill(view.rect(frame), paper)
            .corner_radii(Corners {
                top_left: round(face.top),
                top_right: round(face.top),
                bottom_right: round(face.bottom),
                bottom_left: round(face.bottom),
            })
            .border_widths(Edges {
                top: line(face.top),
                right: px(1.),
                bottom: line(face.bottom),
                left: px(1.),
            })
            .border_color(if picked { theme.accent } else { theme.line }),
    );
    if let (Some(strip), None) = (face.header, done) {
        paint_page_strip(strip, face.close, text, view, theme, window);
    }
    let shows = done.map_or(1., text_shows);
    if shows <= 0. || text != Text::Glyphs {
        return;
    }
    let place = |x: Pixels, top: Pixels, line_height: Pixels| Place {
        origin: view.point(point(x, top)),
        line_height,
        zoom: view.zoom(),
        text_zoom: view.text_zoom(),
    };
    if let Some(top) = face.text_top
        && face.rows.blank
    {
        let words = match face.rows.side {
            Side::Question => tr(NO_QUESTION),
            Side::Answer => tr(NO_ANSWER),
        };
        let words = label(words.into(), style.font_size, window);
        paint_label(
            &words,
            style.font_size,
            place(face.frame.left() + style.inset, top, style.line_height),
            theme.muted.opacity(shows),
            window,
        );
    }
    let Some(band) = face.band else {
        return;
    };
    // A dashed line across the text's width, then the quiet button.
    let left = face.frame.left() + style.inset;
    let right = face.frame.right() - style.inset;
    let y = band.top() + px(5.);
    let mut rule = view.rect(Bounds::from_corners(point(left, y), point(right, y)));
    rule.size.height = px(1.);
    window.paint_quad(gpui::quad(
        rule,
        px(0.),
        gpui::transparent_black(),
        Edges {
            top: px(1.),
            ..Default::default()
        },
        theme.line_2,
        gpui::BorderStyle::Dashed,
    ));
    let words = match face.rows.side {
        Side::Question => tr(SHOW_ANSWER),
        Side::Answer => tr(HIDE_ANSWER),
    };
    let link = theme.ink_2.opacity(shows);
    let icon = px(14.);
    let below = band.size.height - px(5.);
    let mid = y + below / 2. + px(1.);
    let at = view.rect(Bounds::new(point(left, mid - icon / 2.), size(icon, icon)));
    let pen = icons::Pen::sized(f32::from(at.size.width));
    icons::paint(icons::FLIP, pen, link, at, window);
    let size_words = px(crate::ui::TEXT_SM);
    let words = label(words.into(), size_words, window);
    paint_label(
        &words,
        size_words,
        place(left + icon + px(6.), mid - below / 2., below),
        link,
        window,
    );
}

/// The soft accent of the ring round a picked card and its editable form,
/// and of the editable form's Done button.
pub(super) fn page_tint(theme: &Theme) -> Hsla {
    theme.accent_soft
}

/// A page card's tinted strip inside its border, with the stacked-card
/// icon, "Flashcard", and its `×`, on a face and on the editable form alike.
pub(super) fn paint_page_strip(
    strip: Bounds<Pixels>,
    close: Option<Bounds<Pixels>>,
    text: Text,
    view: &ViewMap,
    theme: &Theme,
    window: &mut Window,
) {
    // No band: the caption sits on the card itself, quiet.
    if text != Text::Glyphs {
        return;
    }
    let icon = px(13.);
    let mid = strip.center().y;
    let at = view.rect(Bounds::new(
        point(strip.left() + px(14.), mid - icon / 2.),
        size(icon, icon),
    ));
    let pen = icons::Pen::sized(f32::from(at.size.width));
    icons::paint(icons::CARD, pen, theme.ink_3, at, window);
    let name_size = px(11.5);
    let name = label_weighted(tr(FLASHCARD), name_size, gpui::FontWeight::SEMIBOLD, window);
    let place = Place {
        origin: view.point(point(strip.left() + px(33.), strip.top())),
        line_height: strip.size.height,
        zoom: view.zoom(),
        text_zoom: view.text_zoom(),
    };
    paint_label(&name, name_size, place, theme.ink_3, window);
    if let Some(close) = close {
        let side = px(14.);
        let at = view.rect(Bounds::new(
            point(close.center().x - side / 2., close.center().y - side / 2.),
            size(side, side),
        ));
        let pen = icons::Pen::sized(f32::from(at.size.width));
        // Quiet until it is wanted: the line's colour, which the
        // pointer never needs to find, as the card's other controls.
        icons::paint(icons::CLOSE, pen, theme.ink_4, at, window);
    }
}

/// `words` shaped in the interface's face at `size` and `weight`.
fn label_weighted(
    words: &'static str,
    size: Pixels,
    weight: gpui::FontWeight,
    window: &Window,
) -> gpui::ShapedLine {
    let run = gpui::TextRun {
        len: words.len(),
        font: gpui::Font {
            weight,
            ..gpui::font(crate::ui::text_face())
        },
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(words.into(), size, &[run], None)
}

impl DocumentEditor {
    /// The card a key acts on: the face the caret is on, or a picked box
    /// that holds one card and nothing else.
    pub(super) fn picked_card(&self, cx: &App) -> Option<BlockId> {
        let doc = self.document(cx);
        if let Some(selection) = self.selection {
            let id = selection.head.block;
            return (selection.is_caret() && self.cards.is_face(doc, id)).then_some(id);
        }
        let Some(Pointer::Selected { picked }) = self.canvas.as_ref().map(|c| &c.pointer) else {
            return None;
        };
        let blocks = doc.box_blocks(connect::lone(picked)?)?;
        let block = doc.get(blocks.start).filter(|_| blocks.len() == 1)?;
        (block.kind() == BlockKind::Card).then(|| block.id())
    }

    /// Whether the caret is on a face, where typing changes nothing.
    pub(super) fn caret_on_face(&self, cx: &App) -> bool {
        self.selection.is_some() && self.picked_card(cx).is_some()
    }

    /// `Ctrl+Shift+C` and the Cloze button: the selected words become the
    /// card's next cloze, so nobody types `{{c1::...}}`. A paragraph becomes
    /// a card. One undo step.
    pub(super) fn make_cloze(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.marked.is_some() || self.selection.is_none_or(|s| s.is_caret()) {
            return;
        }
        self.begin_input();
        self.apply(
            |doc, at| {
                Some(Edit::MakeCloze {
                    range: doc.range(at.anchor, at.head)?,
                })
            },
            window,
            cx,
        );
    }

    /// A paste or a drop with the caret in a card puts its images in the
    /// card, as tokens its face and Study show as images: at the caret while
    /// writing, or at the end of the side a face shows. One undo step. False
    /// when the caret is in no card.
    pub(super) fn land_in_card(
        &mut self,
        images: &[Image],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(selection) = self.selection else {
            return false;
        };
        let doc = self.document(cx);
        let id = selection.head.block;
        let Some(block) = doc.block(id).filter(|b| b.kind() == BlockKind::Card) else {
            return false;
        };
        let text = block.text();
        let parts = CardParts::of(text);
        let (anchor, head, line) = if self.cards.is_face(doc, id) {
            let at = match self.cards.side(id) {
                Side::Question => parts.question.end,
                Side::Answer => text.len() as u32,
            };
            let line = self.cards.side(id) == Side::Answer && parts.answer.is_none();
            let at = Caret {
                block: id,
                offset: at,
            };
            (at, at, line)
        } else {
            (selection.anchor, selection.head, false)
        };
        let start = anchor.offset.min(head.offset) as usize;
        let spaced = start > 0 && !text[..start].ends_with([' ', '\n']);
        let tokens: Vec<String> = images.iter().map(|i| image_token(i.hash)).collect();
        let lead = match (line, spaced) {
            (true, _) => "\n",
            (false, true) => " ",
            (false, false) => "",
        };
        let inserted = format!("{lead}{}", tokens.join(" "));
        self.apply(
            |doc, _| {
                Some(Edit::Insert {
                    range: doc.range(anchor, head)?,
                    text: inserted,
                    marks: MarkSet::EMPTY,
                    by: InsertBy::Paste,
                })
            },
            window,
            cx,
        )
    }

    /// Turns a card over, or on a page shows its answer below or hides it.
    /// Nothing is written, so there is no undo step.
    pub(super) fn flip_card(&mut self, id: BlockId, cx: &mut Context<Self>) {
        let boxed = self
            .document(cx)
            .block(id)
            .is_some_and(|block| block.textbox().is_some());
        self.cards.flip(id, motion::enabled() && boxed);
        cx.notify();
    }

    /// `Space` on a picked card flips it, once however long it is held.
    /// Whether the key was the card's.
    pub(super) fn card_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let keystroke = &event.keystroke;
        if keystroke.key != "space" || keystroke.modifiers.modified() || self.draw.is_some() {
            return false;
        }
        let Some(id) = self.picked_card(cx) else {
            return false;
        };
        if !event.is_held {
            self.flip_card(id, cx);
        }
        cx.stop_propagation();
        true
    }

    /// `Enter` on a face writes in it, with the caret at the question's end.
    pub(super) fn write_in_picked(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.picked_card(cx).filter(|_| self.selection.is_some()) else {
            return false;
        };
        let doc = self.document(cx);
        let offset = doc
            .block(id)
            .map_or(0, |block| CardParts::of(block.text()).question.end);
        self.write_in_card(id, offset, cx);
        true
    }

    /// Writes in a card, with the caret at `offset`.
    pub(super) fn write_in_card(&mut self, id: BlockId, offset: u32, cx: &mut Context<Self>) {
        self.cards.write_in(id);
        let at = Caret { block: id, offset };
        self.move_head(at, false, Affinity::Downstream, cx);
    }

    /// `Esc` while writing in a card goes back to its face, picked.
    pub(super) fn stop_writing_card(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(head) = self.selection.map(|selection| selection.head) else {
            return false;
        };
        if self.cards.editing != Some(head.block) {
            return false;
        }
        self.cards.editing = None;
        self.cards.generation += 1;
        self.move_head(head, false, Affinity::Downstream, cx);
        true
    }

    /// A press on a face picks it, and its release flips it; on a page only
    /// a press on its band shows or hides the answer. A double-click writes
    /// in it where it was pressed. Whether the press was on a face.
    pub(super) fn press_card_face(
        &mut self,
        frame: &Frame,
        at: PagePoint,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        if event.modifiers.shift {
            return false;
        }
        let Some(block) = frame.face_at(at) else {
            return false;
        };
        let id = frame.id(block);
        if event.click_count >= 2 {
            self.cards.pressed = None;
            let offset = frame.hit(at).map_or(0, |(spot, _)| spot.offset);
            self.write_in_card(id, offset, cx);
            return true;
        }
        let on_band = frame.face_band_at(at) == Some(block);
        self.cards.pressed = (!frame.on_sheets() || on_band).then_some((id, event.position));
        let start = Caret {
            block: id,
            offset: 0,
        };
        self.move_head(start, false, Affinity::Downstream, cx);
        true
    }

    /// The button went up: a press still on its face was a click.
    pub(super) fn release_card_press(&mut self, cx: &mut Context<Self>) {
        let Some((id, _)) = self.cards.pressed.take() else {
            return;
        };
        if self.picked_card(cx) == Some(id) {
            self.flip_card(id, cx);
        }
    }

    /// The pointing hand over a face, while nothing else has the pointer.
    pub(super) fn card_cursor(
        &self,
        frame: &Frame,
        view: &ViewMap,
        window: &Window,
    ) -> Option<CursorStyle> {
        let free = self.draw.is_none()
            && self.drag.is_none()
            && !self.hand
            && self.canvas.as_ref().is_none_or(|canvas| {
                matches!(
                    canvas.pointer,
                    Pointer::Idle
                        | Pointer::Pending { .. }
                        | Pointer::Editing { .. }
                        | Pointer::Selected { .. }
                        | Pointer::Line { .. }
                )
            });
        let over = view.to_page(window.mouse_position());
        // On a page only the band takes a click.
        let pressable = match frame.on_sheets() {
            true => {
                frame.face_band_at(over).is_some()
                    || frame.face_close_at(over).is_some()
                    || frame.card_done_at(over).is_some()
            }
            false => frame.face_at(over).is_some(),
        };
        (free && pressable).then_some(CursorStyle::PointingHand)
    }

    /// Each page card's band, which a replay finds by its probe, numbered
    /// from the first card's, not by block.
    pub(super) fn face_bands(&self, frame: &Frame) -> Vec<super::line_control::Band> {
        frame
            .face_bands()
            .into_iter()
            .enumerate()
            .map(|(k, (_, band))| super::line_control::Band {
                probe: "card-band",
                block: k,
                bounds: self.view.to_screen(band),
            })
            .collect()
    }

    /// Every face where a settled frame shows it, for `--report-pages`.
    pub(super) fn observe_faces(&self, frame: &Frame, cx: &mut Context<Self>) {
        if !cx.has_global::<PageReport>() || !frame.measured() {
            return;
        }
        let picked = self.picked_card(cx).and_then(|id| frame.index_of(id));
        let faces: Vec<CardFaceLine> = frame.card_faces(picked);
        PageReport::observe_faces(cx, faces);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flumen_model::{Marks, OrderKey, SpaceId};

    const TEXT: &str = "What is WAL?\nWrite-ahead log";

    fn block(n: u8, kind: BlockKind, text: &str) -> Block {
        Block::from_stored(
            BlockId::from_bytes(&[n; 16]).unwrap(),
            SpaceId::from_bytes(&[9; 16]).unwrap(),
            None,
            OrderKey::from_bytes(vec![0x40 + n]).unwrap(),
            kind,
            text.into(),
            Marks::from_spans(text, &[]).unwrap(),
            None,
        )
        .unwrap()
    }

    /// A note of a paragraph, a card, and another paragraph, and the card.
    fn note() -> (Document, BlockId) {
        let blocks = vec![
            block(1, BlockKind::Paragraph, "before"),
            block(2, BlockKind::Card, TEXT),
            block(3, BlockKind::Paragraph, "after"),
        ];
        let card = blocks[1].id();
        let space = blocks[0].space();
        (Document::pages(space, blocks, vec![]).unwrap(), card)
    }

    fn caret(block: BlockId, offset: u32) -> Caret {
        Caret { block, offset }
    }

    #[test]
    fn showing_flipping_and_picking_a_card_never_touch_its_text() {
        let (doc, card) = note();
        let rev = doc.rev();
        let at = Some(Selection::caret(caret(card, 0)));
        let mut faces = CardFaces::default();
        faces.sync(&doc, at);
        for _ in 0..3 {
            faces.flip(card, false);
            faces.sync(&doc, at);
            let _ = faces.spoken(doc.block(card).unwrap());
        }
        faces.write_in(card);
        faces.sync(&doc, at);
        assert_eq!(doc.block(card).unwrap().text(), TEXT, "the text stays");
        assert_eq!(doc.rev(), rev, "nothing was written");
    }

    #[test]
    fn a_flip_turns_a_card_over_and_writing_in_it_turns_it_back() {
        let (doc, card) = note();
        let doc = &doc;
        let mut faces = CardFaces::default();
        assert_eq!(faces.side(card), Side::Question);
        faces.flip(card, false);
        assert_eq!(faces.side(card), Side::Answer);
        faces.flip(card, false);
        assert_eq!(faces.side(card), Side::Question);
        faces.flip(card, false);
        faces.write_in(card);
        assert_eq!(faces.side(card), Side::Question);
        assert!(!faces.is_face(doc, card), "it shows its editable form");
    }

    #[test]
    fn a_card_is_written_in_only_while_the_selection_is_in_it() {
        let (doc, card) = note();
        let doc = &doc;
        let other = doc.get(0).unwrap().id();
        let mut faces = CardFaces::default();
        faces.write_in(card);
        faces.sync(doc, Some(Selection::caret(caret(card, 3))));
        assert_eq!(faces.editing, Some(card));
        let dragged = Selection {
            anchor: caret(card, 3),
            head: caret(other, 0),
        };
        faces.sync(doc, Some(dragged));
        assert_eq!(faces.editing, Some(card), "a drag that started in it");
        faces.sync(doc, Some(Selection::caret(caret(other, 0))));
        assert_eq!(faces.editing, None, "the caret left");
        assert!(faces.is_face(doc, card));
    }

    #[test]
    fn an_edit_that_lands_in_a_card_writes_there_but_a_picked_face_stays() {
        let (doc, card) = note();
        let doc = &doc;
        let other = doc.get(0).unwrap().id();
        let at_card = Some(Selection::caret(caret(card, 2)));
        let mut faces = CardFaces::default();
        faces.sync(doc, Some(Selection::caret(caret(other, 0))));
        faces.landed(doc, at_card);
        assert_eq!(faces.editing, Some(card), "`?? ` from a paragraph");
        let mut picked = CardFaces::default();
        picked.sync(doc, at_card);
        picked.landed(doc, at_card);
        assert_eq!(picked.editing, None, "a stroke drawn while it is picked");
    }

    #[test]
    fn the_arrows_pass_a_face_in_one_step() {
        let (doc, card) = note();
        let doc = &doc;
        let (before, after) = (doc.get(0).unwrap(), doc.get(2).unwrap());
        let faces = CardFaces::default();
        assert_eq!(
            faces.step(doc, caret(card, 5), Dir::Forward),
            Some(caret(after.id(), 0))
        );
        assert_eq!(
            faces.step(doc, caret(card, 5), Dir::Back),
            Some(caret(before.id(), before.text().len() as u32))
        );
        assert_eq!(faces.step(doc, caret(before.id(), 1), Dir::Forward), None);
        let mut writing = CardFaces::default();
        writing.write_in(card);
        assert_eq!(writing.step(doc, caret(card, 5), Dir::Forward), None);
    }

    #[test]
    fn a_selection_takes_a_face_whole() {
        let (doc, card) = note();
        let doc = &doc;
        let before = doc.get(0).unwrap().id();
        let after = doc.get(2).unwrap().id();
        let len = TEXT.len() as u32;
        let faces = CardFaces::default();
        let down = Selection {
            anchor: caret(before, 2),
            head: caret(card, 4),
        };
        assert_eq!(faces.snap(doc, down).head, caret(card, len), "down");
        let up = Selection {
            anchor: caret(after, 2),
            head: caret(card, 4),
        };
        assert_eq!(faces.snap(doc, up).head, caret(card, 0), "up");
        let from = Selection {
            anchor: caret(card, 4),
            head: caret(after, 2),
        };
        assert_eq!(faces.snap(doc, from).anchor, caret(card, 0), "from it");
        let mut writing = CardFaces::default();
        writing.write_in(card);
        assert_eq!(writing.snap(doc, down), down, "the editable form is text");
    }

    #[test]
    fn a_screen_reader_reads_the_question_and_after_a_flip_the_answer() {
        assert_eq!(spoken(TEXT, Side::Question), "What is WAL?");
        assert_eq!(
            spoken(TEXT, Side::Answer),
            "What is WAL?\nAnswer: Write-ahead log"
        );
        assert_eq!(
            spoken("Q only", Side::Answer),
            "Q only\nAnswer: No answer yet"
        );
        assert_eq!(spoken("Q\n", Side::Answer), "Q\nAnswer: No answer yet");
        assert_eq!(spoken("", Side::Question), NO_QUESTION);
    }

    #[test]
    fn a_flip_closes_the_frame_then_opens_it_on_the_new_side() {
        let frame = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(80.)));
        assert_eq!(turning(frame, 0.).size.height, px(80.));
        assert!(turning(frame, 0.5).size.height < px(4.), "edge-on halfway");
        assert_eq!(turning(frame, 0.5).center().y, frame.center().y);
        assert_eq!(text_shows(0.25), 0., "no text until it has turned");
        assert_eq!(text_shows(0.75), 0.5);
        assert_eq!(text_shows(1.), 1.);
    }
}
