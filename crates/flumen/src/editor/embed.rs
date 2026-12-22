//! Note cards and link cards on a note space. A note card shows another
//! note: a page's title and first blocks, read-only, or a note space's or a
//! PDF's title and kind. A link card shows a title over a web address, and
//! Flumen never fetches the page. Each sits alone in its box, as an image
//! does, so it moves, resizes, groups, and joins lines as any box does.
//!
//! What a card shows is read from the library each paint and is never the
//! note space's own text. A page's preview is laid out once per change of
//! that page, at the card's width, in a cache of the editor's own. A
//! double-click, `Enter`, or **Open** opens the note through `OpenNote`,
//! so a focus session's rule on which notes open still holds, or the
//! address through `platform::open_link`.

use crate::i18n::{tr, tx};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use flumen_model::{
    BlockKind, BoxId, BoxSide, BoxText, Edit, EndAt, LINK_CARD_WIDTH, Layout, NOTE_CARD_SIZE,
    NewCard, NoteLinkState, Rev, Selected, Space, SpaceId, TextSize, WebUrl, link_title,
};
use gpui::{
    AnyElement, Context, Entity, Focusable, Pixels, Point, Role, SharedString, Subscription,
    Window, div, prelude::*, px,
};

use super::DocumentEditor;
use super::connect::text_button;
use super::layout;
use super::surface::{self, CardLook, CardPaint, Frame, Metrics, PagePoint, Placed, Shown};
use crate::clock::Clock;
use crate::platform::UI_FONT;
use crate::replay::probe;
use crate::text_field::{Cancelled, Submitted, TextField};
use crate::theme::Theme;

/// The most blocks a page's preview lays out, and the most characters of
/// text it takes, so a long page costs no more than a short one. The
/// characters run out first on all but a page of short lines, which a tall
/// card can show more of.
const PREVIEW_BLOCKS: usize = 40;
const PREVIEW_CHARS: usize = 900;
/// The most notes the card picker lists at once.
const ROWS: usize = 8;

/// A page's preview as last laid out, for the note, its revision, and the
/// card's width and text size it was laid out at.
struct Preview {
    target: SpaceId,
    rev: Rev,
    width: f32,
    size: TextSize,
    /// The card's title, which a first heading that says it leaves out of
    /// the preview.
    title: String,
    frame: Rc<Frame>,
}

/// The previews this editor's cards show, one per card box, so two cards
/// to one page at different sizes each keep their own, and the notes it
/// asked to load, each asked for once.
#[derive(Default)]
pub struct CardPreviews {
    shown: HashMap<BoxId, Preview>,
    loading: HashSet<SpaceId>,
}

/// Where a card made from the picker goes: at a point on the canvas, or at
/// the end of a line let go on empty canvas, joined to where it was pulled
/// from and entering the card by `side`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CardPlace {
    At([f32; 2]),
    Joined {
        from: EndAt,
        side: BoxSide,
        origin: [f32; 2],
        /// Where the line was let go, on screen in the editor.
        at: Point<Pixels>,
    },
}

/// The open note card picker: what it makes, the field its query is typed
/// in, and the row picked.
pub struct CardPick {
    place: CardPlace,
    field: Entity<TextField>,
    pick: usize,
    _events: [Subscription; 3],
}

/// The open **Link card...** form: where the card goes, or the card it
/// changes, its address and its title, and whether the address was
/// refused.
pub struct LinkForm {
    origin: [f32; 2],
    /// The link card it changes, for **Edit link card...**.
    editing: Option<BoxId>,
    /// Where the menu that opened it was, on screen in the editor.
    at: Point<Pixels>,
    url: Entity<TextField>,
    title: Entity<TextField>,
    refused: bool,
    _events: [Subscription; 4],
}

/// A row of the card picker.
#[derive(Clone, PartialEq, Debug)]
enum Row {
    Note {
        id: SpaceId,
        title: SharedString,
    },
    /// Make a note page with this name and show it.
    Create(String),
}

/// What a note card shows, as words, by its note: its title, the muted
/// line under it, how the title looks, and for a live page, the page,
/// whose first blocks show under the title.
pub struct CardFace<'a> {
    pub title: String,
    pub below: Option<String>,
    pub look: CardLook,
    /// Whether it shows a live page, whose first blocks show once its
    /// document is in memory.
    pub live_page: bool,
    pub page: Option<&'a flumen_model::Document>,
}

/// What a note card shows, held for an export or a picture drawn off the
/// window's thread: `CardFace` with its page copied.
#[derive(Clone)]
pub struct CardShows {
    pub title: String,
    pub below: Option<String>,
    pub look: CardLook,
    pub page: Option<flumen_model::Document>,
}

/// What each note card in `doc` shows, by the note it shows, for each note
/// `shows` allows. A card to a note left out paints as "Note card" and
/// nothing more, so a picture an agent asks for tells it nothing of a note
/// it can't see.
pub fn card_shows<P: flumen_model::Persist>(
    library: &flumen_model::Library<P>,
    doc: &flumen_model::Document,
    shows: impl Fn(SpaceId) -> bool,
) -> HashMap<SpaceId, CardShows> {
    doc.iter()
        .filter_map(|(block, _)| Some((block.kind().card_target()?, block)))
        .filter(|(target, _)| shows(*target))
        .map(|(target, block)| {
            let last = block.card_title().unwrap_or_default();
            let face = card_face(library, doc.space(), target, last);
            let shows = CardShows {
                title: face.title,
                below: face.below,
                look: face.look,
                page: face.page.cloned(),
            };
            (target, shows)
        })
        .collect()
}

/// What a card in note `here` showing `target`, which last showed `last`,
/// shows, read from `library`: a page with its document when that is in
/// memory, a note space or a PDF by its kind, a note in the Trash muted,
/// and one deleted for good by its last title, struck through.
pub fn card_face<'a, P: flumen_model::Persist>(
    library: &'a flumen_model::Library<P>,
    here: SpaceId,
    target: SpaceId,
    last: &str,
) -> CardFace<'a> {
    let muted = |title: String, below: &str| CardFace {
        title,
        below: Some(below.to_owned()),
        look: CardLook::Muted,
        live_page: false,
        page: None,
    };
    if target == here {
        return muted(last.to_owned(), tr("A card can\u{2019}t show its own note"));
    }
    let space = library.space(target);
    let title = space.map_or_else(|| last.to_owned(), link_title);
    match (library.note_link_state(target), space.map(Space::layout)) {
        (NoteLinkState::Gone, _) | (_, None) => CardFace {
            title: last.to_owned(),
            below: Some(tr("Deleted").into()),
            look: CardLook::Gone,
            live_page: false,
            page: None,
        },
        (NoteLinkState::Trashed, _) => muted(title, tr("In the Trash")),
        (NoteLinkState::Live, Some(Layout::Canvas)) => CardFace {
            title,
            below: Some(tr("Note space").into()),
            look: CardLook::Live,
            live_page: false,
            page: None,
        },
        (NoteLinkState::Live, Some(Layout::Pdf)) => CardFace {
            title,
            below: Some(tr("PDF").into()),
            look: CardLook::Live,
            live_page: false,
            page: None,
        },
        (NoteLinkState::Live, Some(Layout::Pages)) => CardFace {
            title,
            below: None,
            look: CardLook::Live,
            live_page: true,
            page: library.document(target),
        },
    }
}

/// The first blocks of page `doc`, laid out `width` wide at a small text
/// size, as card box `id` shows them: text only, no images, dividers, or
/// cards, and at most `PREVIEW_BLOCKS` blocks and about `PREVIEW_CHARS`
/// characters. A first heading that says the card's `title` is left out,
/// as the note's own page leaves it out under its head. `None` for a page
/// with no other text.
pub(super) fn preview_frame(
    doc: &flumen_model::Document,
    title: &str,
    id: BoxId,
    width: f32,
    text: BoxText,
    text_system: &gpui::WindowTextSystem,
) -> Option<Frame> {
    let hidden = doc.title_heading(title);
    let size = match text.size {
        TextSize::Huge | TextSize::Large => TextSize::Medium,
        _ => TextSize::Small,
    };
    let room = surface::box_room(
        px(width),
        BoxText {
            size,
            ..BoxText::default()
        },
    );
    // Only the first blocks are read, atoms skipped among them, so a long
    // page costs no more than a short one.
    let scan = PREVIEW_BLOCKS * 4;
    let markers = doc.first_markers(scan);
    let mut chars = 0;
    let mut placed = vec![];
    for ((block, _), marker) in doc.iter().take(scan).zip(markers) {
        if placed.len() >= PREVIEW_BLOCKS || chars >= PREVIEW_CHARS {
            break;
        }
        // The card's title already says the heading that repeats it.
        if hidden == Some(block.id()) {
            continue;
        }
        // A divider shows as on its page; a note card, a link card, or an
        // image with words says them as a line, and one without none.
        let said = match block.kind() {
            BlockKind::Divider => None,
            kind if kind.is_atom() => match said_as_line(block) {
                Some(line) => Some(line),
                None => continue,
            },
            _ => None,
        };
        let block = said.as_ref().unwrap_or(block);
        let cut = cut_block(block, PREVIEW_CHARS - chars);
        let block = cut.as_ref().unwrap_or(block);
        chars += block.text().chars().count();
        let shaped = layout::shape_with(block, room, text_system);
        placed.push(Placed {
            id: block.id(),
            metrics: Metrics::Measured(Rc::new(shaped)),
            marker,
            spare: false,
        });
    }
    if placed.is_empty() {
        return None;
    }
    let run = 0..placed.len();
    let shown = Shown {
        id,
        seq: 0,
        origin: [0., 0.],
        width,
        border: None,
        fill: None,
        text: BoxText {
            size,
            ..BoxText::default()
        },
        frame: flumen_model::BoxFrame::Plain,
        min_height: None,
    };
    Some(surface::place_canvas(placed, vec![(shown, run)]))
}

/// How far apart a new card keeps from what is there, and the step it is
/// tried at, out from where it was wanted.
const FREE_GAP: f32 = 24.;
const FREE_STEP: f32 = 40.;
/// How far out a free place is looked for before the card goes where it
/// was wanted after all.
const FREE_REACH: f32 = 2_000.;

/// The top-left corner nearest `want` where a rectangle of `size` keeps
/// `FREE_GAP` clear of every rectangle in `taken` (`[l, t, r, b]`): `want`
/// itself when that is free, and `want` when nothing within `FREE_REACH`
/// is.
fn free_spot(want: [f32; 2], [w, h]: [f32; 2], taken: &[[f32; 4]]) -> [f32; 2] {
    let free = |[x, y]: [f32; 2]| {
        taken.iter().all(|[l, t, r, b]| {
            x + w + FREE_GAP <= *l
                || *r + FREE_GAP <= x
                || y + h + FREE_GAP <= *t
                || *b + FREE_GAP <= y
        })
    };
    if free(want) {
        return want;
    }
    let rings = (FREE_REACH / FREE_STEP) as i32;
    let mut tries: Vec<(f32, [f32; 2])> = Vec::new();
    for i in -rings..=rings {
        for j in -rings..=rings {
            let (dx, dy) = (i as f32 * FREE_STEP, j as f32 * FREE_STEP);
            tries.push((dx.hypot(dy), [want[0] + dx, want[1] + dy]));
        }
    }
    tries.sort_by(|a, b| a.0.total_cmp(&b.0));
    tries
        .into_iter()
        .map(|(_, at)| at)
        .find(|at| free(*at))
        .unwrap_or(want)
}

/// A note card, a link card, or an image as one line of a preview: its
/// title, or its alt text, in italics. `None` when it has no words.
fn said_as_line(block: &flumen_model::Block) -> Option<flumen_model::Block> {
    let words = match block.kind() {
        BlockKind::NoteCard { .. } => block.card_title().unwrap_or_default().to_owned(),
        BlockKind::Image { .. } => block.alt().to_owned(),
        _ => block.text().to_owned(),
    };
    let words = words.trim();
    if words.is_empty() {
        return None;
    }
    let len = words.len() as u32;
    let marks = flumen_model::Marks::from_spans(
        words,
        &[flumen_model::MarkSpan {
            start: 0,
            end: len,
            mark: flumen_model::Mark::Italic,
        }],
    )
    .unwrap_or_else(|_| flumen_model::Marks::plain(len));
    flumen_model::Block::from_stored(
        block.id(),
        block.space(),
        block.textbox(),
        block.order().clone(),
        BlockKind::Paragraph,
        words.to_owned(),
        marks,
        block.created_at(),
    )
    .ok()
}

/// `block` cut to its first `most` characters, its marks with it, for a
/// preview that shapes no more than it shows. `None` when it is short
/// enough already, or can't be cut.
fn cut_block(block: &flumen_model::Block, most: usize) -> Option<flumen_model::Block> {
    let text = block.text();
    let (end, _) = text.char_indices().nth(most)?;
    let cut = &text[..end];
    let spans: Vec<flumen_model::MarkSpan> = block
        .marks()
        .spans()
        .into_iter()
        .filter(|span| (span.start as usize) < end)
        .map(|span| flumen_model::MarkSpan {
            end: span.end.min(end as u32),
            ..span
        })
        .collect();
    let marks = flumen_model::Marks::from_spans(cut, &spans)
        .unwrap_or_else(|_| flumen_model::Marks::plain(cut.len() as u32));
    flumen_model::Block::from_stored(
        block.id(),
        block.space(),
        block.textbox(),
        block.order().clone(),
        block.kind(),
        cut.to_owned(),
        marks,
        block.created_at(),
    )
    .ok()
}

impl DocumentEditor {
    /// What each note card and link card on the canvas shows, by box index:
    /// read from the library now, never from the note's own text. A page's
    /// preview loads its note once, the first time it shows.
    pub(super) fn card_paints(
        &mut self,
        frame: &Frame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> HashMap<usize, CardPaint> {
        let mut out = HashMap::new();
        if self.canvas.is_none() || self.pdf {
            return out;
        }
        let mut notes = vec![];
        {
            let doc = self.document(cx);
            for (ix, column) in frame.boxes().iter().enumerate() {
                if column.blocks.is_empty() {
                    continue;
                }
                let Some(block) = doc.block(frame.id(column.blocks.start)) else {
                    continue;
                };
                match block.kind() {
                    BlockKind::LinkCard => {
                        out.insert(
                            ix,
                            CardPaint {
                                title: SharedString::default(),
                                below: block.url().map(|url| SharedString::from(url.to_owned())),
                                look: CardLook::Live,
                                preview: None,
                            },
                        );
                    }
                    BlockKind::NoteCard { target } => {
                        let last = block.card_title().unwrap_or_default().to_owned();
                        let width = f32::from(column.bounds.size.width);
                        notes.push((ix, column.id, target, last, width, column.text));
                    }
                    _ => {}
                }
            }
        }
        let drawn: HashSet<BoxId> = notes.iter().map(|(_, id, ..)| *id).collect();
        for (ix, id, target, last, width, text) in notes {
            let paint = self.note_card_paint(id, target, last, width, text, window, cx);
            out.insert(ix, paint);
        }
        // A card gone from the canvas keeps no preview.
        self.card_previews.shown.retain(|id, _| drawn.contains(id));
        out
    }

    /// What note card `id` to `target` shows, which last showed `last`.
    #[expect(clippy::too_many_arguments, reason = "what one card is painted from")]
    fn note_card_paint(
        &mut self,
        id: BoxId,
        target: SpaceId,
        last: String,
        width: f32,
        text: BoxText,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> CardPaint {
        let face = card_face(self.library.read(cx), self.space, target, &last);
        let (title, below, look, page) = (face.title, face.below, face.look, face.live_page);
        let preview = match page {
            true => self.card_preview(id, target, &title, width, text, window, cx),
            false => None,
        };
        CardPaint {
            title: title.into(),
            below: below.map(SharedString::from),
            look,
            preview,
        }
    }

    /// The first blocks of page `target`, laid out `width` wide at the
    /// card's small text, read from its document and never from what a
    /// tab shows of its history. A page not in memory yet loads once, and
    /// the card shows its title alone until it has.
    #[expect(clippy::too_many_arguments, reason = "what one preview is made from")]
    fn card_preview(
        &mut self,
        id: BoxId,
        target: SpaceId,
        title: &str,
        width: f32,
        text: BoxText,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Rc<Frame>> {
        let library = self.library.read(cx);
        let Some(doc) = library.document(target) else {
            if library.needs_document(target) && self.card_previews.loading.insert(target) {
                self.load_card_note(target, cx);
            }
            return None;
        };
        if let Some(kept) = self.card_previews.shown.get(&id)
            && kept.target == target
            && kept.rev == doc.rev()
            && kept.width == width
            && kept.size == text.size
            && kept.title == title
        {
            return Some(kept.frame.clone());
        }
        let rev = doc.rev();
        let Some(frame) = preview_frame(doc, title, id, width, text, window.text_system()) else {
            self.card_previews.shown.remove(&id);
            return None;
        };
        let frame = Rc::new(frame);
        self.card_previews.shown.insert(
            id,
            Preview {
                target,
                rev,
                width,
                size: text.size,
                title: title.to_owned(),
                frame: frame.clone(),
            },
        );
        Some(frame)
    }

    /// Loads `target`'s document for a card's preview, then paints again.
    /// A load that fails leaves the card showing its title alone.
    fn load_card_note(&mut self, target: SpaceId, cx: &mut Context<Self>) {
        let Some(writer) = cx
            .try_global::<crate::pdf::PdfWriter>()
            .map(|w| w.0.clone())
        else {
            return;
        };
        let loading = crate::loads::load(&writer, &self.library, target, cx);
        cx.spawn(async move |editor, cx| {
            if let Err(reason) = loading.await {
                eprintln!("flumen: a note card's note didn't load: {reason}");
            }
            let _ = editor.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// The card alone in box `id`, when it is one: its block's kind and
    /// its address.
    fn card_in(&self, id: BoxId, cx: &gpui::App) -> Option<(BlockKind, Option<String>)> {
        let doc = self.document(cx);
        let run = doc.box_blocks(id)?;
        let block = doc.get(run.start)?;
        block
            .kind()
            .is_embed()
            .then(|| (block.kind(), block.url().map(str::to_owned)))
    }

    /// The note card or link card picked alone, which **Open** and `Enter`
    /// open.
    pub(super) fn card_pick(&self, cx: &gpui::App) -> Option<BoxId> {
        let id = self.lone_box()?;
        self.card_in(id, cx).map(|_| id)
    }

    /// Opens what card box `id` shows: its note in its tab, through
    /// `OpenNote`, or its address in the browser. A note in the Trash
    /// offers to restore it, and one deleted for good does nothing. True
    /// when `id` is a card.
    pub(super) fn open_card(
        &mut self,
        id: BoxId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((kind, url)) = self.card_in(id, cx) else {
            return false;
        };
        match kind {
            BlockKind::NoteCard { target } if target != self.space => {
                match self.library.read(cx).note_link_state(target) {
                    NoteLinkState::Live => super::link::open_note(target, window, cx),
                    NoteLinkState::Trashed => {
                        let at = self.card_corner(id).unwrap_or_default();
                        self.offer_restore(target, at, cx);
                    }
                    NoteLinkState::Gone => {}
                }
            }
            BlockKind::LinkCard => {
                if let Some(url) = url.as_deref().and_then(WebUrl::parse) {
                    super::link::open(&url, cx);
                }
            }
            _ => {}
        }
        true
    }

    /// The bottom-left corner of box `id` on screen, in the editor, where
    /// an offer about its card opens.
    fn card_corner(&self, id: BoxId) -> Option<Point<Pixels>> {
        let frame = self.frame.as_ref()?;
        let column = frame.boxes().iter().find(|column| column.id == id)?;
        let outline = column.outline();
        let corner = PagePoint::new(f32::from(outline.left()), f32::from(outline.bottom()) - 18.);
        Some(self.view.to_window(corner) - self.view.viewport().origin)
    }

    /// **Note card**: opens the picker, which makes a card in the free
    /// space nearest the middle of the view.
    pub(super) fn open_note_card_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.canvas.is_none() || self.pdf {
            return;
        }
        let [w, h] = NOTE_CARD_SIZE;
        let middle = self.view.to_page(self.view.viewport().center()).coords();
        let want = [middle[0] - w / 2., middle[1] - h / 2.];
        let taken = self.taken_on_canvas(cx);
        // The card's own frame reaches past its text as any box's does.
        let [px, py] =
            flumen_model::box_pad(self.next_frame(), flumen_model::BoxHolds::Text, false);
        let at = free_spot(
            [want[0] - px, want[1] - py],
            [w + 2. * px, h + 2. * py],
            &taken,
        );
        let origin = [at[0] + px, at[1] + py];
        self.open_card_pick(CardPlace::At(origin), window, cx);
    }

    /// **Flashcard** on a note space, as the design's: an empty card in the
    /// free space nearest the middle of the view at once, with the caret
    /// in its question.
    pub(super) fn place_card_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.canvas.is_none() || self.pdf {
            return;
        }
        let pane = f32::from(self.view.viewport().size.width);
        let [px, py] =
            flumen_model::box_pad(self.next_frame(), flumen_model::BoxHolds::Text, false);
        let (w, h) = (super::fit::starting_width(pane), 140.);
        let middle = self.view.to_page(self.view.viewport().center()).coords();
        let taken = self.taken_on_canvas(cx);
        let at = free_spot([middle[0] - w / 2., middle[1] - h / 2.], [w, h], &taken);
        // A pending click centres the card's first row on it.
        let row = f32::from(super::layout::BlockStyle::of(BlockKind::Card).line_height);
        let click = PagePoint::new(at[0] + px, at[1] + py + row / 2.);
        self.pending_kind = BlockKind::Card;
        self.set_pointer(super::pointer::Pointer::Pending { at: click });
        self.begin_input();
        self.start_box("", flumen_model::InsertBy::Typing, window, cx);
        cx.notify();
    }

    /// Where boxes, shapes, and ink are on the canvas, as `[l, t, r, b]`.
    fn taken_on_canvas(&self, cx: &Context<Self>) -> Vec<[f32; 4]> {
        let Some(frame) = self.frame.as_ref() else {
            return Vec::new();
        };
        let doc = self.document(cx);
        let boxes = frame.boxes().iter().map(|column| {
            let outline = column.outline();
            [
                f32::from(outline.left()),
                f32::from(outline.top()),
                f32::from(outline.right()),
                f32::from(outline.bottom()),
            ]
        });
        let shapes = doc
            .shapes()
            .filter_map(|shape| super::picks::placed_shape(frame, shape))
            .map(|placed| placed.bounds());
        let ink = doc.strokes().filter_map(|stroke| {
            let flumen_model::InkAnchor::Canvas { origin } = stroke.anchor() else {
                return None;
            };
            let [l, t, r, b] = stroke.bounds();
            Some([origin[0] + l, origin[1] + t, origin[0] + r, origin[1] + b])
        });
        boxes.chain(shapes).chain(ink).collect()
    }

    /// Opens the note card picker for a card at `place`.
    pub(super) fn open_card_pick(
        &mut self,
        place: CardPlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let field = cx.new(|cx| {
            TextField::new(tx("Find a note"), cx)
                .named(tx("Note to show"))
                .compact()
        });
        let events = [
            cx.subscribe_in(&field, window, |editor, _, _: &Submitted, window, cx| {
                editor.card_pick_enter(window, cx)
            }),
            cx.subscribe_in(&field, window, |editor, _, _: &Cancelled, window, cx| {
                editor.close_card_pick(window, cx)
            }),
            cx.observe(&field, |editor, _, cx| {
                if let Some(pick) = editor.card_pick.as_mut() {
                    pick.pick = 0;
                }
                cx.notify();
            }),
        ];
        window.focus(&field.focus_handle(cx), cx);
        self.card_pick = Some(CardPick {
            place,
            field,
            pick: 0,
            _events: events,
        });
        cx.notify();
    }

    /// Closes the picker and makes nothing.
    fn close_card_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.card_pick.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// The rows for what is typed: the notes whose title holds it, the one
    /// used last first, then the row that makes a page of that name.
    fn note_card_rows(&self, cx: &gpui::App) -> Vec<Row> {
        let Some(pick) = self.card_pick.as_ref() else {
            return vec![];
        };
        let typed = pick.field.read(cx).text().trim().to_owned();
        let lower = typed.to_lowercase();
        let here = self.space;
        let library = self.library.read(cx);
        let mut rows: Vec<Row> = library
            .recent_where(ROWS, |space: &Space| {
                space.id() != here
                    && !space.is_inbox()
                    && link_title(space).to_lowercase().contains(&lower)
            })
            .into_iter()
            .map(|space| Row::Note {
                id: space.id(),
                title: link_title(space).into(),
            })
            .collect();
        if !typed.is_empty() && flumen_model::Title::parse(&typed).is_some() {
            rows.push(Row::Create(typed));
        }
        rows
    }

    /// `Up` or `Down` in the picker's field. True when the picker took it.
    pub(super) fn card_pick_step(&mut self, down: bool, cx: &mut Context<Self>) -> bool {
        let rows = self.note_card_rows(cx).len();
        let Some(pick) = self.card_pick.as_mut() else {
            return false;
        };
        pick.pick = match down {
            true => (pick.pick + 1).min(rows.saturating_sub(1)),
            false => pick.pick.saturating_sub(1),
        };
        cx.notify();
        true
    }

    fn card_pick_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.note_card_rows(cx);
        let Some(pick) = self.card_pick.as_ref() else {
            return;
        };
        match rows.get(pick.pick.min(rows.len().saturating_sub(1))) {
            Some(row) => self.accept_card(row.clone(), window, cx),
            None => self.close_card_pick(window, cx),
        }
    }

    /// Makes a card showing `row`'s note where the picker was opened for,
    /// making the page first for the last row.
    fn accept_card(&mut self, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pick) = self.card_pick.take() else {
            return;
        };
        window.focus(&self.focus, cx);
        let now = Clock::now(cx);
        let target = match row {
            Row::Note { id, .. } => Some(id),
            Row::Create(name) => self.library.update(cx, |library, cx| {
                let id = library.create_named_page(&name, now);
                cx.notify();
                id
            }),
        };
        let Some(target) = target else {
            cx.notify();
            return;
        };
        let card = NewCard::Note {
            target,
            title: String::new(),
        };
        self.make_card(card, pick.place, window, cx);
    }

    /// Makes `card` at `place` as one undo step, picked.
    fn make_card(
        &mut self,
        card: NewCard,
        place: CardPlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (width, height) = match card {
            NewCard::Note { .. } => (NOTE_CARD_SIZE[0], Some(NOTE_CARD_SIZE[1])),
            NewCard::Link { .. } => (LINK_CARD_WIDTH, None),
        };
        let (origin, from) = match place {
            CardPlace::At(origin) => (origin, None),
            CardPlace::Joined {
                from, side, origin, ..
            } => (origin, Some((from, side))),
        };
        let edit = Edit::AddCard {
            card,
            origin,
            width,
            height,
            from,
        };
        self.begin_input();
        if self.commit(Selected::Nothing, edit, window, cx) {
            self.reveal = true;
        }
        cx.notify();
    }

    /// The card picker, while it is open: at the end of the line it joins,
    /// or under the top of the view.
    pub(super) fn card_pick_list(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pick = self.card_pick.as_ref()?;
        let rows = self.note_card_rows(cx);
        let view = self.view.viewport();
        let width = px(300.);
        let at = match pick.place {
            CardPlace::Joined { at, .. } => at,
            CardPlace::At(_) => gpui::point((view.size.width - width) / 2., px(56.)),
        };
        let height = px(76. + 30. * rows.len() as f32);
        let room = (view.size.width - width - px(8.)).max(px(8.));
        let left = (at.x - px(8.)).clamp(px(8.), room);
        let top = match at.y + height > view.size.height - self.foot_room() {
            true => (at.y - height).max(px(8.)),
            false => at.y,
        };
        let chosen = pick.pick.min(rows.len().saturating_sub(1));
        let frame = crate::keys::hold(div(), "card-pick", false, cx);
        let items = rows.into_iter().enumerate().map(|(k, row)| {
            let hover = theme.hover;
            let (label, create) = match &row {
                Row::Note { title, .. } => (title.clone(), false),
                Row::Create(name) => (
                    trf!("Create note \u{201c}{name}\u{201d}", name = name).into(),
                    true,
                ),
            };
            let picked = row.clone();
            div()
                .id(("card-pick", k))
                .role(Role::ListBoxOption)
                .aria_label(label.clone())
                .aria_selected(k == chosen)
                .relative()
                .flex()
                .items_center()
                .h(px(28.))
                .px(px(8.))
                .rounded(px(6.))
                .text_size(px(13.))
                .hover(move |s| s.bg(hover))
                .when(k == chosen, |item| item.bg(theme.selected))
                .when(create, |item| item.text_color(theme.link))
                .child(probe("card-pick-row", k))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .cursor_pointer()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |editor, _, window, cx| {
                        cx.stop_propagation();
                        editor.accept_card(picked.clone(), window, cx);
                    }),
                )
        });
        Some(
            frame
                .id("card-pick")
                .absolute()
                .left(left)
                .top(top)
                .w(width)
                .p(px(6.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .shadow_md()
                .occlude()
                .font_family(UI_FONT)
                .text_color(theme.text)
                .on_key_down(cx.listener(|editor, event: &gpui::KeyDownEvent, _, cx| {
                    let down = match event.keystroke.key.as_str() {
                        "down" => true,
                        "up" => false,
                        _ => return,
                    };
                    if editor.card_pick_step(down, cx) {
                        cx.stop_propagation();
                    }
                }))
                .child(
                    div()
                        .px(px(8.))
                        .pb(px(2.))
                        .text_size(px(11.))
                        .text_color(theme.muted)
                        .child(tr("Show a note here")),
                )
                .child(div().px(px(2.)).pb(px(4.)).child(pick.field.clone()))
                .children(items)
                .child(probe("card-pick", 0))
                .into_any_element(),
        )
    }

    /// **Link card...** from the empty canvas's menu, opened at `at` on
    /// screen in the editor: the form, for a card where the menu's press
    /// waits.
    pub(super) fn link_card_here(
        &mut self,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(spot) = self.pending() else {
            return;
        };
        self.open_link_form(spot.coords(), at, window, cx);
    }

    /// `K`, or **Link card...** in the palette: the form, for a card at the
    /// middle of the view.
    pub(super) fn link_card_by_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let middle = self.view.to_page(self.view.viewport().center()).coords();
        let origin = [middle[0] - LINK_CARD_WIDTH / 2., middle[1] - 30.];
        let width = self.view.viewport().size.width;
        let at = gpui::point((width - px(300.)) / 2., px(56.));
        self.open_link_form(origin, at, window, cx);
    }

    /// **Link card...** from the empty canvas's menu at `at`, on screen in
    /// the editor, for a card whose text starts at `origin`.
    pub(super) fn open_link_form(
        &mut self,
        origin: [f32; 2],
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.canvas.is_none() || self.pdf {
            return;
        }
        let url = cx.new(|cx| {
            TextField::new(tx("Web address, like example.com"), cx)
                .named(tx("Link card address"))
                .compact()
        });
        let title = cx.new(|cx| {
            TextField::new(tx("Title (optional)"), cx)
                .named(tx("Link card title"))
                .compact()
        });
        let events = [
            cx.subscribe_in(&url, window, |editor, _, _: &Submitted, window, cx| {
                editor.submit_link_form(window, cx)
            }),
            cx.subscribe_in(&title, window, |editor, _, _: &Submitted, window, cx| {
                editor.submit_link_form(window, cx)
            }),
            cx.subscribe_in(&url, window, |editor, _, _: &Cancelled, window, cx| {
                editor.close_link_form(window, cx)
            }),
            cx.subscribe_in(&title, window, |editor, _, _: &Cancelled, window, cx| {
                editor.close_link_form(window, cx)
            }),
        ];
        window.focus(&url.focus_handle(cx), cx);
        self.link_form = Some(LinkForm {
            origin,
            editing: None,
            at,
            url,
            title,
            refused: false,
            _events: events,
        });
        cx.notify();
    }

    fn close_link_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.link_form.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// Makes the link card the form holds. An address a link can't open
    /// keeps the form open and says so.
    fn submit_link_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.link_form.as_mut() else {
            return;
        };
        let typed = form.url.read(cx).text().trim().to_owned();
        let Some(url) = WebUrl::from_typed(&typed) else {
            form.refused = true;
            let field = form.url.clone();
            window.focus(&field.focus_handle(cx), cx);
            cx.notify();
            return;
        };
        let title = form.title.read(cx).text().trim().to_owned();
        let (origin, editing) = (form.origin, form.editing);
        self.link_form = None;
        window.focus(&self.focus, cx);
        let card = NewCard::Link { title, url };
        match editing {
            Some(id) => {
                self.begin_input();
                let at = Selected::Objects {
                    boxes: [id].into_iter().collect(),
                    strokes: Default::default(),
                    shapes: Default::default(),
                    lines: Default::default(),
                };
                self.commit(at, Edit::SetCard { id, card }, window, cx);
                cx.notify();
            }
            None => self.make_card(card, CardPlace::At(origin), window, cx),
        }
    }

    /// **Edit link card...** on a picked link card: the form, holding its
    /// address and title, which change it as one undo step.
    pub(super) fn edit_link_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.card_pick(cx) else {
            return;
        };
        let doc = self.document(cx);
        let Some(block) = doc.box_blocks(id).and_then(|run| doc.get(run.start)) else {
            return;
        };
        let (Some(url), title) = (block.url().map(str::to_owned), block.text().to_owned()) else {
            return;
        };
        let at = self.card_corner(id).unwrap_or_default();
        self.open_link_form([0., 0.], at, window, cx);
        if let Some(form) = self.link_form.as_mut() {
            form.editing = Some(id);
            form.url.update(cx, |field, cx| field.set_text(&url, cx));
            form.title
                .update(cx, |field, cx| field.set_text(&title, cx));
        }
    }

    /// Whether the card picked alone is a link card.
    pub(super) fn link_card_picked(&self, cx: &gpui::App) -> bool {
        self.card_pick(cx)
            .and_then(|id| self.card_in(id, cx))
            .is_some_and(|(kind, _)| kind == BlockKind::LinkCard)
    }

    /// The **Link card...** form, while it is open.
    pub(super) fn link_form_card(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let form = self.link_form.as_ref()?;
        let view = self.view.viewport();
        let width = px(300.);
        let room = (view.size.width - width - px(8.)).max(px(8.));
        let left = (form.at.x - px(8.)).clamp(px(8.), room);
        let height = px(124.);
        let top = match form.at.y + height > view.size.height - self.foot_room() {
            true => (form.at.y - height).max(px(8.)),
            false => form.at.y,
        };
        let hint = match form.refused {
            true => tr("That isn\u{2019}t a web address a card can open"),
            false => tr("Flumen opens it in your browser and never fetches it"),
        };
        let (word, name) = match form.editing {
            Some(_) => (tr("Save"), tr("Save the link card")),
            None => (tr("Add"), tr("Add the link card")),
        };
        let add = text_button("link-card-add", 0, word, name, false, theme)
            .cursor_pointer()
            .on_click(cx.listener(|editor, _, window, cx| editor.submit_link_form(window, cx)));
        Some(
            crate::keys::hold(div(), "link-card-form", false, cx)
                .id("link-card-form")
                .absolute()
                .left(left)
                .top(top)
                .w(width)
                .p(px(6.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.raised)
                .shadow_sm()
                .occlude()
                .child(form.url.clone())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().flex_1().child(form.title.clone()))
                        .child(add),
                )
                .child(
                    div()
                        .px(px(4.))
                        .font_family(UI_FONT)
                        .text_size(px(11.))
                        .text_color(if form.refused {
                            theme.text
                        } else {
                            theme.muted
                        })
                        .child(hint),
                )
                .child(probe("link-card-form", 0))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, OnceLock};

    use flumen_model::{Block, BlockId, BlockKind, Document, Marks, OrderKey, SpaceId};
    use gpui::{TextSystem, WindowTextSystem};

    use super::*;

    fn text_system() -> WindowTextSystem {
        static TEXT_SYSTEM: OnceLock<Arc<TextSystem>> = OnceLock::new();
        let text_system = TEXT_SYSTEM
            .get_or_init(|| {
                let platform = gpui_platform::current_platform(false);
                Arc::new(TextSystem::new(platform.text_system()))
            })
            .clone();
        WindowTextSystem::new(text_system)
    }

    /// A page of `texts`, one paragraph each.
    fn page(texts: &[String]) -> Document {
        let space = SpaceId::from_bytes(&[3; 16]).unwrap();
        let blocks = texts
            .iter()
            .zip(1u8..)
            .map(|(text, n)| {
                Block::from_stored(
                    BlockId::from_bytes(&[n; 16]).unwrap(),
                    space,
                    None,
                    OrderKey::from_bytes(vec![n]).unwrap(),
                    BlockKind::Paragraph,
                    text.clone(),
                    Marks::plain(text.len() as u32),
                    None,
                )
                .unwrap()
            })
            .collect();
        Document::pages(space, blocks, vec![]).unwrap()
    }

    #[test]
    fn a_new_card_goes_in_the_free_space_nearest_where_it_was_wanted() {
        // Nothing there: where it was wanted.
        assert_eq!(free_spot([0., 0.], [100., 50.], &[]), [0., 0.]);
        // A box right there: the nearest place clear of it.
        let taken = [[-20., -20., 200., 120.]];
        let at = free_spot([0., 0.], [100., 50.], &taken);
        let [l, t, r, b] = taken[0];
        let clear = at[0] + 100. + FREE_GAP <= l
            || r + FREE_GAP <= at[0]
            || at[1] + 50. + FREE_GAP <= t
            || b + FREE_GAP <= at[1];
        assert!(clear, "{at:?}");
        assert!(at[0].abs().hypot(at[1].abs()) < 300., "nearby: {at:?}");
        // Everything near taken: where it was wanted after all.
        let wall = [[-5000., -5000., 5000., 5000.]];
        assert_eq!(free_spot([0., 0.], [100., 50.], &wall), [0., 0.]);
    }

    #[test]
    fn a_preview_shapes_no_more_than_its_first_blocks_and_characters() {
        let wts = text_system();
        let id = BoxId::from_bytes(&[5; 16]).unwrap();
        // One block far longer than a preview shows.
        let huge = page(&["word ".repeat(20_000)]);
        let frame = preview_frame(&huge, "", id, 280., BoxText::default(), &wts).unwrap();
        let shaped = frame.layout(0).unwrap();
        let bytes = shaped.rows().last().unwrap().bytes.end as usize;
        assert!(
            bytes <= PREVIEW_CHARS,
            "cut within the block: {bytes} bytes shaped"
        );
        // Many short blocks: only the first few are placed.
        let many: Vec<String> = (0..100).map(|n| format!("Line {n}")).collect();
        let frame = preview_frame(&page(&many), "", id, 280., BoxText::default(), &wts).unwrap();
        assert_eq!(frame.len(), PREVIEW_BLOCKS);
    }

    #[test]
    fn a_preview_leaves_out_a_first_heading_that_says_the_cards_title() {
        let wts = text_system();
        let id = BoxId::from_bytes(&[5; 16]).unwrap();
        let space = SpaceId::from_bytes(&[3; 16]).unwrap();
        let block = |n: u8, kind, text: &str| {
            Block::from_stored(
                BlockId::from_bytes(&[n; 16]).unwrap(),
                space,
                None,
                OrderKey::from_bytes(vec![n]).unwrap(),
                kind,
                text.to_owned(),
                Marks::plain(text.len() as u32),
                None,
            )
            .unwrap()
        };
        let h1 = BlockKind::Heading(flumen_model::HeadingLevel::One);
        let doc = Document::pages(
            space,
            vec![
                block(1, h1, "Tour note"),
                block(2, BlockKind::Paragraph, "First line"),
            ],
            vec![],
        )
        .unwrap();
        let shown = |title: &str| {
            let frame = preview_frame(&doc, title, id, 280., BoxText::default(), &wts).unwrap();
            (0..frame.len()).map(|ix| frame.id(ix)).collect::<Vec<_>>()
        };
        let (heading, line) = (
            BlockId::from_bytes(&[1; 16]).unwrap(),
            BlockId::from_bytes(&[2; 16]).unwrap(),
        );
        assert_eq!(shown("tour note"), vec![line], "the title says it once");
        assert_eq!(shown("Another name"), vec![heading, line]);
    }
}
