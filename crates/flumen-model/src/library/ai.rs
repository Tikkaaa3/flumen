//! AI apps' (MCP) note operations with hard `#ai`-tag allowlist isolation,
//! silent creation (no tab/focus hijack), ink-safe edits, reverse `.canvas`
//! import, and full `Ctrl+Z` undo through `Tx`.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use super::ai_scope::AiGate;
use super::note_links::NoteNames;
use super::{Change, Library, Loaded, Persist, changes, notes, prune_card_study, touch};
use crate::code_lang::CodeLang;
use crate::connection::{BoxSide, Connection, ConnectionChange, End, EndAt, Head, LineStyle, Tint};
use crate::document::{BlockKind, Copied, Document, HeadingLevel, Held, Layered, Selected, Tx};
use crate::edit::{Class, Reorder};
use crate::id::{BlockId, BoxId, ConnectionId, GroupId, ShapeId, SpaceId, TagId};
use crate::image::Image;
use crate::ink::{InkAnchor, InkColor, InkWidth};
use crate::markdown_import::{
    ParsedBlock, link_note_titles, parse_canvas_markdown, parse_inline_markdown, parse_markdown,
};
use crate::marks::{LinkTarget, MarkSet, Marks};
use crate::shape::{Dash, Fill, Gradient, Look, Rough, Shape, ShapeKind, check_box, within_reach};
use crate::space::{Layout, Space, Title};
use crate::tag::{Tag, TagColor, TagName};
use crate::textbox::{BoxFill, BoxText, TextBox};
use crate::time::Timestamp;

/// The most matches one `PageOp::ReplaceText` with `all` replaces. Each
/// one rewrites its block's text, so a find of one letter in a long page
/// would otherwise hold the app for minutes.
pub const REPLACE_ALL_MAX: usize = 2_000;

/// Default allowlist tag for AI apps (MCP) access.
pub const DEFAULT_AI_TAG: &str = "ai";

/// Why an AI note operation was refused.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum AiNoteError {
    /// Either the note does not exist, is trashed, is the Inbox, or does not
    /// carry the configured allowlist tag. Returned identically in every case
    /// so untagged notes are never revealed.
    NotFound,
    /// The note's document has not been loaded into memory yet.
    NeedsDocument(SpaceId),
    /// A Pages operation was called on a Canvas note or vice versa.
    WrongLayout,
    /// Invalid input (missing block ID, invalid geometry, etc.).
    InvalidOp(String),
    /// Operation `index` of a call (counting from 0 in the ops given) was
    /// refused, so nothing in the call was applied.
    InOp { index: usize, message: String },
}

impl AiNoteError {
    /// This error as operation `index`'s.
    fn in_op(self, index: usize) -> AiNoteError {
        match self {
            AiNoteError::InvalidOp(message) => AiNoteError::InOp { index, message },
            other => other,
        }
    }
}

/// One ink-safe edit operation on a Note Page.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PageOp {
    /// Parses Markdown and appends blocks at the end without touching existing
    /// blocks or ink anchors.
    AppendMarkdown { markdown: String },
    /// Inserts parsed Markdown blocks immediately after `block_id`.
    InsertAfter { block_id: BlockId, markdown: String },
    /// Inserts parsed Markdown blocks immediately before `block_id`.
    InsertBefore { block_id: BlockId, markdown: String },
    /// Puts blocks the caller parsed, images among them, at `at`.
    InsertBlocks {
        at: InsertAt,
        blocks: Vec<ParsedBlock>,
    },
    /// Gives an image block alt text; empty clears it.
    SetAlt { block_id: BlockId, alt: String },
    /// Gives a card the colour of its edge strip, or takes it off.
    SetColor {
        block_id: BlockId,
        color: Option<TagColor>,
    },
    /// Updates a single block in place, keeping its `BlockId` and shifting ink
    /// anchors cleanly.
    /// `markdown` must make one block; on a code block it is the raw code.
    /// `lang` sets a code block's language.
    UpdateBlock {
        block_id: BlockId,
        kind: Option<BlockKind>,
        markdown: Option<String>,
        done: Option<bool>,
        lang: Option<CodeLang>,
    },
    /// Replaces `find` with `replace`, keeping the matched text's marks and
    /// the ink anchored around it. In `block_id`, or anywhere in the note
    /// when it is `None`. `find` must match exactly once unless `all`, which
    /// replaces every match.
    ReplaceText {
        block_id: Option<BlockId>,
        find: String,
        replace: String,
        all: bool,
    },
    /// Removes one block; any ink anchored to it moves safely to its neighbour.
    RemoveBlock { block_id: BlockId },
}

/// What `Library::apply_ai_page_ops` did.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct PageEdits {
    /// Each block the call added and kept, in order.
    pub added: Vec<BlockId>,
    /// Each block that was there before the call and changed, in order.
    pub updated: Vec<BlockId>,
    /// Each block that was there before the call and is gone, with the
    /// kind it had.
    pub removed: Vec<(BlockId, BlockKind)>,
    /// How many matches `PageOp::ReplaceText` replaced.
    pub replaced: usize,
    /// Blocks where a replaced span mixed marks (bold and plain, say), so
    /// the new text took the marks where the change starts.
    pub mixed_marks: Vec<BlockId>,
}

/// What `Library::add_ai_flashcards` added.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct AddedCards {
    /// Each card's block, in order.
    pub blocks: Vec<BlockId>,
    /// On a Space, the new text box holding the cards and its top-left
    /// corner.
    pub node: Option<(BoxId, [f32; 2])>,
}

/// Where `PageOp::InsertBlocks` puts its blocks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InsertAt {
    End,
    After(BlockId),
    Before(BlockId),
}

/// Where an AI edit puts a node, a shape, or an edge in the note's one
/// paint order, which its boxes and drawings share.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CanvasLayer {
    /// Above everything.
    Front,
    /// Under everything, as a background band or frame goes.
    Back,
}

/// A text node to create on a Note Space (Canvas).
#[derive(Clone, PartialEq, Debug)]
pub struct CanvasNodeSpec {
    /// Optional client-supplied alias (used by edges in the same call).
    pub key: Option<String>,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    /// The least height of the node as a read gives its height: its frame,
    /// its text's padding included. Its text can still make it taller.
    pub height: Option<f32>,
    pub border: Option<Tint>,
    pub markdown: String,
    pub layer: Option<CanvasLayer>,
    /// An image already stored, which the node shows instead of text.
    pub image: Option<Image>,
    /// An image node's alt text.
    pub alt: String,
    /// What paints under the box's text: a palette colour, which may run
    /// into a second one.
    pub fill: Option<BoxFill>,
    /// A note card or a link card the node shows instead of text.
    pub card: Option<NodeCard>,
}

/// What a node shows as a card. A note is named first, by a path an agent
/// gives or a title a file gives, and the caller looks it up as its scope
/// allows before the node is made.
#[derive(Clone, PartialEq, Debug)]
pub enum NodeCard {
    /// A note not looked up yet, by its path or title.
    Named(String),
    /// A note looked up, with its title now.
    Note { target: SpaceId, title: String },
    /// A web address under a title; a blank title shows the address.
    Link { url: crate::WebUrl, title: String },
    /// An update to a link card: a new address, a new title, or both. What
    /// it leaves out stays as the card has it.
    LinkChange {
        url: Option<crate::WebUrl>,
        title: Option<String>,
    },
}

impl NodeCard {
    /// The card as a new card's edit takes it. `None` for a note not yet
    /// looked up.
    fn new_card(&self) -> Option<crate::NewCard> {
        match self {
            NodeCard::Named(_) | NodeCard::LinkChange { .. } => None,
            NodeCard::Note { target, title } => Some(crate::NewCard::Note {
                target: *target,
                title: title.clone(),
            }),
            NodeCard::Link { url, title } => Some(crate::NewCard::Link {
                url: url.clone(),
                title: title.clone(),
            }),
        }
    }
}

/// The least height a new note card's text keeps, and the width it takes,
/// when nothing gives them: room for a title and a few lines.
pub const NOTE_CARD_SIZE: [f32; 2] = [280., 150.];
/// The width a new link card takes when nothing gives one.
pub const LINK_CARD_WIDTH: f32 = 280.;

/// A shape to create on a Note Space (Canvas).
#[derive(Clone, PartialEq, Debug)]
pub struct CanvasShapeSpec {
    /// Optional client-supplied alias (used by edges in the same call).
    pub key: Option<String>,
    pub kind: ShapeKind,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub angle: f32,
    pub look: Look,
    pub layer: Option<CanvasLayer>,
    /// Text Flumen centres on the shape as a text node grouped with it, so
    /// the two move, align, and delete together.
    pub label: Option<ShapeLabel>,
    /// A frame's title; other kinds keep none.
    pub title: String,
}

/// A shape's label: its Markdown and where on the shape it sits.
#[derive(Clone, PartialEq, Debug)]
pub struct ShapeLabel {
    pub markdown: String,
    pub at: LabelAt,
}

/// Where a label sits on its shape, centred across it either way.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum LabelAt {
    /// In the middle, as a box or a node's name goes.
    #[default]
    Middle,
    /// Along the top inside edge, as a band's or a frame's title goes.
    Top,
}

/// How wide one text box's widest row is and how tall its text is, in page
/// units, as the editor lays it out. The app measures with its own text
/// system; a label is placed from it.
pub type MeasureBox<'a> = &'a dyn Fn(&Document, BoxId) -> [f32; 2];

/// Where one end of an imported edge attaches.
#[derive(Clone, PartialEq, Debug)]
pub enum CanvasEdgeEndSpec {
    /// Either a key from `add_nodes`/`add_shapes` or an existing `BoxId`/`ShapeId` string.
    Target {
        id: String,
        side: BoxSide,
        /// Explicit hint when caller wrote `fromShape`/`toShape` vs `fromNode`/`toNode`.
        prefer_shape: bool,
    },
    Free {
        at: [f32; 2],
    },
}

/// An edge / arrow to create on a Note Space (Canvas).
#[derive(Clone, PartialEq, Debug)]
pub struct CanvasEdgeSpec {
    /// Optional client-supplied alias, given back with the edge's id.
    pub key: Option<String>,
    pub from: CanvasEdgeEndSpec,
    pub from_head: Head,
    pub to: CanvasEdgeEndSpec,
    pub to_head: Head,
    pub label: String,
    pub line: LineStyle,
    pub look: Look,
    pub layer: Option<CanvasLayer>,
}

/// Full specification for creating a new Note Space (Canvas) from `.canvas` JSON.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct CanvasSpec {
    pub nodes: Vec<CanvasNodeSpec>,
    pub shapes: Vec<CanvasShapeSpec>,
    pub edges: Vec<CanvasEdgeSpec>,
}

/// Targeted update for an existing Canvas text box.
#[derive(Clone, PartialEq, Debug)]
pub struct CanvasNodeUpdate {
    pub id: BoxId,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub width: Option<f32>,
    /// A new least height, as CanvasNodeSpec::height counts it, or
    /// Some(None) to let its text alone set its height.
    pub height: Option<Option<f32>>,
    pub border: Option<Option<Tint>>,
    pub markdown: Option<String>,
    pub layer: Option<CanvasLayer>,
    /// An image node's new alt text; empty clears it.
    pub alt: Option<String>,
    /// A new background, or `Some(None)` to take it off.
    pub fill: Option<Option<BoxFill>>,
    /// What a card node shows now: another note, or another address and
    /// title. A note card stays a note card and a link card a link card.
    pub card: Option<NodeCard>,
    /// A colour for every flashcard the box holds, after its new text, or
    /// `Some(None)` to take theirs off.
    pub card_color: Option<Option<TagColor>>,
}

/// Partial style update for an existing shape so unspecified fields keep their
/// current values instead of resetting to defaults.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct CanvasLookPatch {
    pub stroke: Option<InkColor>,
    pub fill: Option<Fill>,
    pub fill_color: Option<InkColor>,
    pub width: Option<InkWidth>,
    pub dash: Option<Dash>,
    pub rough: Option<Rough>,
    pub round: Option<bool>,
    pub opacity: Option<u8>,
    /// A solid fill's gradient, or `Some(None)` to take it off.
    pub gradient: Option<Option<Gradient>>,
}

impl CanvasLookPatch {
    pub fn apply(self, mut look: Look) -> Look {
        if let Some(v) = self.stroke {
            look.stroke = v;
        }
        if let Some(v) = self.fill {
            look.fill = v;
        }
        if let Some(v) = self.fill_color {
            look.fill_color = v;
        }
        if let Some(v) = self.width {
            look.width = v;
        }
        if let Some(v) = self.dash {
            look.dash = v;
        }
        if let Some(v) = self.rough {
            look.rough = v;
        }
        if let Some(v) = self.round {
            look.round = v;
        }
        if let Some(v) = self.opacity {
            look.opacity = v;
        }
        if let Some(v) = self.gradient {
            look.gradient = v;
        }
        look.clamped()
    }
}

/// Targeted update for an existing Canvas shape.
#[derive(Clone, PartialEq, Debug)]
pub struct CanvasShapeUpdate {
    pub id: ShapeId,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub angle: Option<f32>,
    pub look: Option<CanvasLookPatch>,
    pub layer: Option<CanvasLayer>,
    /// A new label, placed again from scratch; empty Markdown removes it.
    pub label: Option<ShapeLabel>,
    /// A frame's new title.
    pub title: Option<String>,
}

/// Targeted update for an existing Canvas edge / arrow. A new `from` or
/// `to` moves that end onto another node, shape, or point; a side alone
/// moves the end around what it is on.
#[derive(Clone, PartialEq, Debug)]
pub struct CanvasEdgeUpdate {
    pub id: ConnectionId,
    pub label: Option<String>,
    pub tint: Option<Tint>,
    pub from_head: Option<Head>,
    pub to_head: Option<Head>,
    pub line: Option<LineStyle>,
    pub from: Option<CanvasEdgeEndSpec>,
    pub to: Option<CanvasEdgeEndSpec>,
    pub from_side: Option<BoxSide>,
    pub to_side: Option<BoxSide>,
    pub look: Option<CanvasLookPatch>,
    pub layer: Option<CanvasLayer>,
}

/// Incremental, ink-safe edits on an existing Note Space (Canvas).
#[derive(Clone, PartialEq, Default, Debug)]
pub struct CanvasOps {
    pub add_nodes: Vec<CanvasNodeSpec>,
    pub update_nodes: Vec<CanvasNodeUpdate>,
    pub remove_nodes: Vec<BoxId>,
    pub add_shapes: Vec<CanvasShapeSpec>,
    pub update_shapes: Vec<CanvasShapeUpdate>,
    pub remove_shapes: Vec<ShapeId>,
    pub add_edges: Vec<CanvasEdgeSpec>,
    pub update_edges: Vec<CanvasEdgeUpdate>,
    pub remove_edges: Vec<ConnectionId>,
}

/// IDs created when importing a new Note Space.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CreatedCanvas {
    pub space_id: SpaceId,
    pub node_ids: Vec<(Option<String>, BoxId)>,
    pub shape_ids: Vec<(Option<String>, ShapeId)>,
    pub edge_ids: Vec<(Option<String>, ConnectionId)>,
    /// Each labelled shape and the text node that labels it.
    pub shape_labels: Vec<(ShapeId, BoxId)>,
}

/// IDs created when updating an existing Note Space.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct UpdatedCanvas {
    pub added_nodes: Vec<(Option<String>, BoxId)>,
    pub added_shapes: Vec<(Option<String>, ShapeId)>,
    pub added_edges: Vec<(Option<String>, ConnectionId)>,
    /// Each shape this call labelled or placed again, and its label node.
    pub shape_labels: Vec<(ShapeId, BoxId)>,
    /// What the call's removals took away.
    pub removed: Removed,
}

/// What a canvas update removed: the nodes, shapes, and edges it named,
/// and what went with them, each line that ended on a removed node or
/// shape (or a removed shape's label) and each removed shape's label node.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct Removed {
    pub nodes: Vec<BoxId>,
    pub shapes: Vec<ShapeId>,
    /// Every line removed, the named ones first.
    pub edges: Vec<ConnectionId>,
    pub label_nodes: Vec<BoxId>,
}

/// The lines in `doc` that `ends` says end on what is being removed.
fn lines_ending(doc: &Document, ends: impl Fn(&Connection) -> bool) -> Vec<ConnectionId> {
    let mut lines: Vec<&Connection> = doc.connections().filter(|line| ends(line)).collect();
    lines.sort_by_key(|line| (line.seq(), line.id()));
    lines.into_iter().map(Connection::id).collect()
}

impl<P: Persist> Library<P> {
    /// Resolves the `TagId` of the configured allowlist tag (case-insensitive).
    pub fn ai_tag_id(&self, allowlist_tag: &str) -> Option<TagId> {
        let name = parse_allowlist_tag(allowlist_tag)?;
        self.tags.find(&name.key())
    }

    /// Hard allowlist gate: true ONLY when `space` is an active, non-Inbox
    /// note carrying `allowlist_tag`.
    pub fn is_ai_note(&self, space: SpaceId, allowlist_tag: &str) -> bool {
        let Some(tag_id) = self.ai_tag_id(allowlist_tag) else {
            return false;
        };
        self.spaces
            .get(&space)
            .is_some_and(|s| s.is_active() && !s.is_inbox() && s.tags().contains(&tag_id))
    }

    /// Lists every active, non-Inbox note carrying `allowlist_tag`, most
    /// recently updated first.
    pub fn ai_notes(&self, allowlist_tag: &str) -> Vec<&Space> {
        let Some(tag_id) = self.ai_tag_id(allowlist_tag) else {
            return Vec::new();
        };
        let mut out: Vec<&Space> = self
            .spaces
            .values()
            .filter(|s| s.is_active() && !s.is_inbox() && s.tags().contains(&tag_id))
            .collect();
        out.sort_by_key(|s| Reverse((s.updated_at(), s.id())));
        out
    }

    /// When `space` is a trashed, non-Inbox note carrying `allowlist_tag`,
    /// the note and when it went to the Trash.
    pub fn trashed_ai_note(
        &self,
        space: SpaceId,
        allowlist_tag: &str,
    ) -> Option<(&Space, Timestamp)> {
        let tag_id = self.ai_tag_id(allowlist_tag)?;
        let note = self.spaces.get(&space)?;
        match note.lifecycle() {
            crate::Lifecycle::Trashed { at }
                if !note.is_inbox() && note.tags().contains(&tag_id) =>
            {
                Some((note, at))
            }
            _ => None,
        }
    }

    /// Every trashed note carrying `allowlist_tag`, with when it went to the
    /// Trash, the one trashed last first.
    pub fn trashed_ai_notes(&self, allowlist_tag: &str) -> Vec<(&Space, Timestamp)> {
        let Some(tag_id) = self.ai_tag_id(allowlist_tag) else {
            return Vec::new();
        };
        let mut out: Vec<(&Space, Timestamp)> = self
            .spaces
            .values()
            .filter(|s| !s.is_inbox() && s.tags().contains(&tag_id))
            .filter_map(|s| match s.lifecycle() {
                crate::Lifecycle::Trashed { at } => Some((s, at)),
                crate::Lifecycle::Active => None,
            })
            .collect();
        out.sort_by_key(|(s, at)| Reverse((*at, s.id())));
        out
    }

    /// Creates a new Note Page silently (without changing `self.ui`), populates
    /// it with `blocks`, tags it with `allowlist_tag` and `extra_tags`, records
    /// an undo step, and commits immediately.
    pub fn create_ai_page(
        &mut self,
        title: Option<&str>,
        blocks: Vec<ParsedBlock>,
        allowlist_tag: &str,
        extra_tags: &[TagName],
        now: Timestamp,
    ) -> Result<(SpaceId, Vec<BlockId>), AiNoteError> {
        let allow_name = parse_allowlist_tag(allowlist_tag)
            .ok_or_else(|| AiNoteError::InvalidOp("invalid allowlist tag".into()))?;
        // The bridge links only notes it may see, so `[[Title]]` for any
        // other note stays text.
        let mut blocks = blocks;
        let names = NoteNames::of(self.ai_notes(allowlist_tag).into_iter());
        link_note_titles(&mut blocks, &|title| names.find(title));
        let (id, block_ids, mut batch) = self.build_page(title, blocks, now);
        self.apply_ai_tags(id, &allow_name, extra_tags, now, &mut batch);
        self.commit(batch);
        self.sink.commit_now();
        Ok((id, block_ids))
    }

    /// Makes a note page of `blocks` tagged with `tags`, as **Open** does
    /// with a Markdown or text file, commits it, and opens it in the tabs.
    /// A tag in `withheld`, the AI apps' allowlist tag, is left off, since a
    /// file can't share a note with AI apps; the name of the first one left
    /// off comes back with the new note.
    pub fn import_page(
        &mut self,
        title: Option<&str>,
        blocks: Vec<ParsedBlock>,
        tags: &[String],
        withheld: &[&str],
        now: Timestamp,
    ) -> (SpaceId, Option<String>) {
        let mut blocks = blocks;
        let names = NoteNames::of(
            self.spaces
                .values()
                .filter(|s| s.is_active() && !s.is_inbox()),
        );
        link_note_titles(&mut blocks, &|title| names.find(title));
        let (id, _, mut batch) = self.build_page(title, blocks, now);
        // Opening a file is no undo step: `Ctrl+Z` right after would empty
        // the page it opened.
        if let Some(loaded) = self.documents.get_mut(&id) {
            loaded.history = crate::history::History::default();
        }
        let mut left_off = None;
        if let Some(mut space) = self.spaces.get(&id).cloned().filter(|_| !tags.is_empty()) {
            left_off = self.tag_named(&mut space, tags, withheld, now, &mut batch);
            self.spaces.insert(id, space.clone());
            batch.push(Change::Space(space));
        }
        self.commit(batch);
        self.sink.commit_now();
        self.open_space(id, now);
        (id, left_off)
    }

    /// Makes a note space from `spec`, untagged, as **Open** does with an
    /// image, commits it, and opens it in the tabs.
    pub fn import_canvas(
        &mut self,
        title: Option<&str>,
        spec: CanvasSpec,
        measure: MeasureBox<'_>,
        now: Timestamp,
    ) -> Result<SpaceId, AiNoteError> {
        let (created, batch) = self.build_canvas(title, spec, measure, now)?;
        self.commit(batch);
        self.sink.commit_now();
        self.open_space(created.space_id, now);
        Ok(created.space_id)
    }

    /// A new note page holding `blocks`, with one undo step, and the
    /// changes that store it, not yet committed.
    pub(super) fn build_page(
        &mut self,
        title: Option<&str>,
        blocks: Vec<ParsedBlock>,
        now: Timestamp,
    ) -> (SpaceId, Vec<BlockId>, Vec<Change>) {
        let mut space = Space::new(Layout::Pages, now);
        if let Some(title) = title.and_then(Title::parse) {
            space.set_title(Some(title), now);
            space.set_auto_title(false);
        }
        let id = space.id();
        self.spaces.insert(id, space.clone());
        let mut batch = vec![Change::Space(space)];
        let block_ids = self.fill_page(id, blocks, now, &mut batch);
        (id, block_ids, batch)
    }

    /// Fills held note page `id`, which has no document in memory yet, with
    /// `blocks` as one undo step, and adds the changes that store them to
    /// `batch`. Gives the ids of the blocks it holds.
    pub(super) fn fill_page(
        &mut self,
        id: SpaceId,
        blocks: Vec<ParsedBlock>,
        now: Timestamp,
        batch: &mut Vec<Change>,
    ) -> Vec<BlockId> {
        let copies = copies_of(blocks, now);

        let Library {
            spaces,
            documents,
            tasks,
            ..
        } = self;
        let loaded = documents
            .entry(id)
            .or_insert_with(|| Loaded::new(Document::new(id, Layout::Pages)));
        if copies.is_empty() {
            loaded
                .document
                .iter()
                .map(|(b, _)| b.id())
                .collect::<Vec<_>>()
        } else {
            let mut tx = Tx::new(&mut loaded.document, now);
            let range = tx.append_filling(copies);
            let ids: Vec<BlockId> = range.map(|ix| tx.block(ix).id()).collect();
            let records = tx.finish();
            batch.extend(changes(&loaded.document, &records, tasks, now));
            notes::retitle(spaces, &loaded.document, batch);
            loaded.history.record(
                &loaded.document,
                records,
                Selected::Nothing,
                Selected::Nothing,
                Class::Standalone,
                now,
            );
            ids
        }
    }

    /// Creates a new Note Space (Canvas) silently from a `CanvasSpec` (nodes,
    /// shapes, and box/shape/free-end edges), tags it with `allowlist_tag` and
    /// `extra_tags`, records an undo step, and commits immediately.
    pub fn create_ai_canvas(
        &mut self,
        title: Option<&str>,
        spec: CanvasSpec,
        allowlist_tag: &str,
        extra_tags: &[TagName],
        measure: MeasureBox<'_>,
        now: Timestamp,
    ) -> Result<CreatedCanvas, AiNoteError> {
        let allow_name = parse_allowlist_tag(allowlist_tag)
            .ok_or_else(|| AiNoteError::InvalidOp("invalid allowlist tag".into()))?;
        let (created, mut batch) = self.build_canvas(title, spec, measure, now)?;
        self.apply_ai_tags(created.space_id, &allow_name, extra_tags, now, &mut batch);
        self.commit(batch);
        self.sink.commit_now();
        Ok(created)
    }

    /// A new note space built from `spec`, with one undo step, and the
    /// changes that store it, not yet committed. Nothing is added when the
    /// spec is refused.
    pub(super) fn build_canvas(
        &mut self,
        title: Option<&str>,
        spec: CanvasSpec,
        measure: MeasureBox<'_>,
        now: Timestamp,
    ) -> Result<(CreatedCanvas, Vec<Change>), AiNoteError> {
        validate_canvas_additions(&spec.nodes, &spec.shapes)?;

        let mut space = Space::new(Layout::Canvas, now);
        if let Some(title) = title.and_then(Title::parse) {
            space.set_title(Some(title), now);
            space.set_auto_title(false);
        }
        let id = space.id();

        // Build and validate the entire Canvas document BEFORE inserting into
        // `self.spaces`/`self.documents`, so a failing edge never leaves an
        // untagged ghost space behind.
        let built = canvas_document(id, spec, &[], measure, &|_| None, now)?;
        self.spaces.insert(id, space.clone());
        let mut batch = vec![Change::Space(space)];
        let created = self.hold_canvas(built, now, &mut batch);
        Ok((created, batch))
    }

    /// Holds a note space's document that `canvas_document` built, as one
    /// undo step, and adds the changes that store it to `batch`.
    pub(super) fn hold_canvas(
        &mut self,
        (loaded, records, added): BuiltCanvas,
        now: Timestamp,
        batch: &mut Vec<Change>,
    ) -> CreatedCanvas {
        let id = loaded.document.space();
        let (node_ids, shape_ids, edge_ids) = (added.nodes, added.shapes, added.edges);
        let shape_labels = added.labels;
        self.hold_document(loaded, records, now, batch);
        CreatedCanvas {
            space_id: id,
            node_ids,
            shape_ids,
            edge_ids,
            shape_labels,
        }
    }

    /// Marks an allowlist-tagged note changed at `now`, as an AI apps tag
    /// change does.
    pub fn touch_ai_note(&mut self, space: SpaceId, allowlist_tag: &str, now: Timestamp) {
        self.touch_gated(AiGate::Tag(allowlist_tag), space, now);
    }

    pub(super) fn touch_gated(&mut self, gate: AiGate<'_>, space: SpaceId, now: Timestamp) {
        if !self.gate_allows(gate, space) {
            return;
        }
        let mut batch = Vec::new();
        touch(&mut self.spaces, space, now, &mut batch);
        self.commit(batch);
    }

    /// Applies ink-safe edit operations to an allowlist-tagged Note Page in one
    /// `Tx` (one `Ctrl+Z` undo step).
    pub fn apply_ai_page_ops(
        &mut self,
        space: SpaceId,
        allowlist_tag: &str,
        rename: Option<&str>,
        ops: Vec<PageOp>,
        now: Timestamp,
    ) -> Result<PageEdits, AiNoteError> {
        self.page_ops_gated(AiGate::Tag(allowlist_tag), space, rename, ops, now)
    }

    pub(super) fn page_ops_gated(
        &mut self,
        gate: AiGate<'_>,
        space: SpaceId,
        rename: Option<&str>,
        ops: Vec<PageOp>,
        now: Timestamp,
    ) -> Result<PageEdits, AiNoteError> {
        if !self.gate_allows(gate, space) {
            return Err(AiNoteError::NotFound);
        }
        let layout = self.spaces.get(&space).map(Space::layout);
        if layout != Some(Layout::Pages) {
            return Err(AiNoteError::WrongLayout);
        }
        if !self.documents.contains_key(&space) {
            return Err(AiNoteError::NeedsDocument(space));
        }
        // An AI app's change is never final: its history keeps the note as
        // it was.
        self.sink.keep_version(space);

        // The notes this note links that the caller can't see: it wrote
        // its ops against a copy where their links are hidden, so a find
        // matches and quotes that copy, an edit into one is refused, and a
        // block it writes back keeps the user's link.
        let hidden_titles = self.hidden_in(gate, &self.documents[&space].document);
        let hidden = |note: SpaceId| hidden_titles.get(&note).cloned();

        // Validate every targeted block ID up front so no partial mutation happens.
        {
            let doc = &self.documents[&space].document;
            let check = |op: &PageOp| -> Result<(), AiNoteError> {
                match op {
                    PageOp::AppendMarkdown { .. } => {}
                    PageOp::InsertBlocks { at, .. } => {
                        if let InsertAt::After(block_id) | InsertAt::Before(block_id) = at
                            && doc.index_of(*block_id).is_none()
                        {
                            return Err(AiNoteError::InvalidOp(format!(
                                "block {block_id} isn't in this note; read the note with blocks: true for current block ids"
                            )));
                        }
                    }
                    PageOp::SetAlt { block_id, .. } => {
                        if !doc.block(*block_id).is_some_and(|b| b.kind().is_image()) {
                            return Err(AiNoteError::InvalidOp(format!(
                                "block {block_id} is not an image in this note"
                            )));
                        }
                    }
                    PageOp::SetColor { block_id, .. } => {
                        if !doc
                            .block(*block_id)
                            .is_some_and(|b| b.kind() == BlockKind::Card)
                        {
                            return Err(AiNoteError::InvalidOp(format!(
                                "block {block_id} is not a card in this note; color is a card's edge strip"
                            )));
                        }
                    }
                    PageOp::InsertAfter { block_id, .. }
                    | PageOp::InsertBefore { block_id, .. }
                    | PageOp::RemoveBlock { block_id } => {
                        if doc.index_of(*block_id).is_none() {
                            return Err(AiNoteError::InvalidOp(format!(
                                "block {block_id} isn't in this note; read the note with blocks: true for current block ids"
                            )));
                        }
                    }
                    PageOp::UpdateBlock {
                        block_id,
                        kind,
                        done,
                        lang,
                        markdown,
                    } => {
                        let Some(block) = doc.block(*block_id) else {
                            return Err(AiNoteError::InvalidOp(format!(
                                "block {block_id} isn't in this note; read the note with blocks: true for current block ids"
                            )));
                        };
                        if block.kind().is_image() {
                            return Err(AiNoteError::InvalidOp(format!(
                                "cannot edit image block {block_id} as text"
                            )));
                        }
                        if block.kind() == BlockKind::Divider
                            && markdown.is_none()
                            && kind.is_none()
                        {
                            return Err(AiNoteError::InvalidOp(format!(
                                "block {block_id} is a divider and holds no text; send markdown to replace it"
                            )));
                        }
                        if kind.is_some_and(BlockKind::is_image) {
                            return Err(AiNoteError::InvalidOp(
                                "cannot change a text block into an image".into(),
                            ));
                        }
                        // `done` ticks a checklist item; it never turns another
                        // block into one unless `kind: "check"` asks.
                        let becomes = kind.unwrap_or(block.kind());
                        if lang.is_some() && !becomes.is_code() {
                            return Err(AiNoteError::InvalidOp(format!(
                                "lang only applies to code blocks, and block {block_id} would be {} {}; send kind: \"code\" with lang to make it one",
                                article(kind_name(becomes)),
                                kind_name(becomes)
                            )));
                        }
                        if done.is_some() && !matches!(becomes, BlockKind::Check { .. }) {
                            let what = kind_name(becomes);
                            return Err(AiNoteError::InvalidOp(match kind {
                                Some(_) => format!(
                                    "done only applies to checklist items, and kind {what} isn't one; send kind: \"check\" with done, or leave done out"
                                ),
                                None => format!(
                                    "block {block_id} is {} {what}, not a checklist item; send kind: \"check\" with done to turn it into one",
                                    article(what)
                                ),
                            }));
                        }
                    }
                    PageOp::ReplaceText { block_id, find, .. } => {
                        if find.is_empty() {
                            return Err(AiNoteError::InvalidOp(
                                "find text must not be empty".into(),
                            ));
                        }
                        let Some(block_id) = block_id else {
                            return Ok(());
                        };
                        let Some(block) = doc.block(*block_id) else {
                            return Err(AiNoteError::InvalidOp(format!(
                                "block {block_id} isn't in this note; read the note with blocks: true for current block ids"
                            )));
                        };
                        if block.kind().is_image() {
                            return Err(AiNoteError::InvalidOp(format!(
                                "cannot replace text in image block {block_id}"
                            )));
                        }
                    }
                }
                Ok(())
            };
            for (index, op) in ops.iter().enumerate() {
                check(op).map_err(|err| err.in_op(index))?;
            }
        }

        // `[[Title]]` links a note the bridge may see, or one this note
        // already links by that text, so a note that goes out as Markdown
        // and comes back keeps its links. Any other stays text.
        // Through a scope, a title names the visible note nearest to this
        // one's folder, so `[[Roadmap]]` in one project's Log links that
        // project's Roadmap.
        let names = match gate {
            AiGate::Scope(scope) => self.ai_note_names(scope, self.space_folder(space)),
            AiGate::Tag(_) => NoteNames::of(self.gate_notes(gate).into_iter()),
        }
        .holding(&self.documents[&space].document);
        let resolve = |title: &str| names.find(title);

        // Run all ops inside `Tx` and roll back cleanly if any op fails, BEFORE
        // renaming or committing anything.
        let (records, edits) = {
            let loaded = self
                .documents
                .get_mut(&space)
                .ok_or(AiNoteError::NeedsDocument(space))?;
            let before: HashSet<BlockId> = loaded
                .document
                .iter()
                .map(|(block, _)| block.id())
                .collect();
            let mut tx = Tx::new(&mut loaded.document, now);
            let mut touched_ids = Vec::new();
            let mut removed = Vec::new();
            let mut replaced = 0;
            let mut mixed_marks = Vec::new();
            // The op being applied, which names it when it fails.
            let mut at_op = 0;

            let run_ops = || -> Result<(), AiNoteError> {
                for (index, op) in ops.into_iter().enumerate() {
                    at_op = index;
                    match op {
                        PageOp::AppendMarkdown { markdown } => {
                            let copies = markdown_to_copies(&markdown, &resolve, now);
                            if !copies.is_empty() {
                                let range = tx.append_filling(copies);
                                touched_ids.extend(range.map(|ix| tx.block(ix).id()));
                            }
                        }
                        PageOp::InsertAfter { block_id, markdown } => {
                            let Some(ix) = tx.document().index_of(block_id) else {
                                return Err(AiNoteError::InvalidOp(format!(
                                    "block {block_id} isn't in this note; read the note with blocks: true for current block ids"
                                )));
                            };
                            let copies = markdown_to_copies(&markdown, &resolve, now);
                            if !copies.is_empty() {
                                touched_ids.extend(tx.insert_copies_after(ix, copies));
                            }
                        }
                        PageOp::InsertBefore { block_id, markdown } => {
                            let Some(ix) = tx.document().index_of(block_id) else {
                                return Err(AiNoteError::InvalidOp(format!(
                                    "block {block_id} isn't in this note; read the note with blocks: true for current block ids"
                                )));
                            };
                            let copies = markdown_to_copies(&markdown, &resolve, now);
                            if !copies.is_empty() {
                                touched_ids.extend(tx.insert_copies_before(ix, copies));
                            }
                        }
                        PageOp::InsertBlocks { at, mut blocks } => {
                            link_note_titles(&mut blocks, &resolve);
                            let copies = copies_of(blocks, now);
                            if copies.is_empty() {
                                continue;
                            }
                            let ix_of = |id: BlockId, tx: &Tx<'_>| {
                                tx.document().index_of(id).ok_or_else(|| {
                                    AiNoteError::InvalidOp(format!("block {id} isn't in this note; read the note with blocks: true for current block ids"))
                                })
                            };
                            match at {
                                InsertAt::End => {
                                    let range = tx.append_filling(copies);
                                    touched_ids.extend(range.map(|ix| tx.block(ix).id()));
                                }
                                InsertAt::After(id) => {
                                    let ix = ix_of(id, &tx)?;
                                    touched_ids.extend(tx.insert_copies_after(ix, copies));
                                }
                                InsertAt::Before(id) => {
                                    let ix = ix_of(id, &tx)?;
                                    touched_ids.extend(tx.insert_copies_before(ix, copies));
                                }
                            }
                        }
                        PageOp::SetAlt { block_id, alt } => {
                            let Some(ix) = tx.document().index_of(block_id) else {
                                return Err(AiNoteError::InvalidOp(format!(
                                    "block {block_id} isn't in this note; read the note with blocks: true for current block ids"
                                )));
                            };
                            tx.set_alt(ix, &alt);
                            touched_ids.push(block_id);
                        }
                        PageOp::SetColor { block_id, color } => {
                            let Some(ix) = tx.document().index_of(block_id) else {
                                return Err(AiNoteError::InvalidOp(format!(
                                    "block {block_id} isn't in this note; read the note with blocks: true for current block ids"
                                )));
                            };
                            if tx.block(ix).kind() != BlockKind::Card {
                                return Err(AiNoteError::InvalidOp(format!(
                                    "block {block_id} is not a card in this note; color is a card's edge strip"
                                )));
                            }
                            tx.set_color(ix, color);
                            touched_ids.push(block_id);
                        }
                        PageOp::UpdateBlock {
                            block_id,
                            kind,
                            markdown,
                            done,
                            lang,
                        } => {
                            let Some(ix) = tx.document().index_of(block_id) else {
                                return Err(AiNoteError::InvalidOp(format!(
                                    "block {block_id} isn't in this note; read the note with blocks: true for current block ids"
                                )));
                            };
                            let current_kind = tx.block(ix).kind();
                            let current_text = tx.block(ix).text().to_owned();
                            let current_marks = tx.block(ix).marks().clone();
                            // The caller's copy of the block, each link to a
                            // note it can't see as it read it.
                            let (shown_before, spans) = tx.document().masked_block(ix, &hidden);
                            let (own_text, own_marks) =
                                (current_text.clone(), current_marks.clone());
                            let kept = KeptLinks {
                                shown: &shown_before,
                                spans: &spans,
                                text: &own_text,
                                marks: &own_marks,
                            };
                            let writes_text = markdown.is_some();

                            // A divider given text becomes a paragraph, unless
                            // its Markdown is a divider again.
                            let mut target_kind = kind.unwrap_or(match current_kind {
                                BlockKind::Divider => BlockKind::Paragraph,
                                other => other,
                            });
                            // Checked above: `done` comes only with a checklist item.
                            if let (Some(done_flag), BlockKind::Check { .. }) = (done, target_kind)
                            {
                                target_kind = BlockKind::Check { done: done_flag };
                            }
                            // Checked above: `lang` comes only with a code block.
                            if let Some(lang) = lang {
                                target_kind = BlockKind::Code(lang);
                            }
                            // A list line's Markdown sets its depth too.
                            let mut new_depth: Option<u8> = None;
                            let (target_text, target_marks) = match markdown {
                                Some(md) => {
                                    if target_kind.is_code() {
                                        let code = raw_code(&md);
                                        let marks = Marks::plain(code.len() as u32);
                                        (code, marks)
                                    } else {
                                        let mut parsed = parse_markdown(&md);
                                        link_note_titles(&mut parsed, &resolve);
                                        if parsed.len() > 1 {
                                            return Err(AiNoteError::InvalidOp(format!(
                                                "change takes one block's Markdown, and this makes {}; change block {block_id} with the first and add the rest with an insert op after it",
                                                parsed.len()
                                            )));
                                        }
                                        match parsed.into_iter().next() {
                                            Some(only) if target_kind == BlockKind::Card => {
                                                match only.kind == BlockKind::Card {
                                                    true => (only.text, only.marks),
                                                    false => {
                                                        let norm = md
                                                            .replace("\r\n", "\n")
                                                            .replace('\r', "\n");
                                                        parse_card_inline(&norm)
                                                    }
                                                }
                                            }
                                            Some(only) if !only.kind.is_image() => {
                                                if kind.is_none()
                                                    && done.is_none()
                                                    && only.kind != BlockKind::Paragraph
                                                {
                                                    target_kind = only.kind;
                                                }
                                                if only.kind.is_list() {
                                                    new_depth = list_depth(tx.document(), ix, &md);
                                                }
                                                (only.text, only.marks)
                                            }
                                            _ => parse_inline_markdown(&md),
                                        }
                                    }
                                }
                                None => {
                                    let text = if !target_kind.is_multiline()
                                        && current_text.contains('\n')
                                    {
                                        current_text.replace('\n', " ")
                                    } else {
                                        current_text
                                    };
                                    let marks = if target_kind.is_code()
                                        || current_marks.len() as usize != text.len()
                                    {
                                        Marks::plain(text.len() as u32)
                                    } else {
                                        current_marks
                                    };
                                    (text, marks)
                                }
                            };
                            // A link to a note the caller can't see stays
                            // exactly as it is, at its place, or the change
                            // is refused.
                            let (target_text, target_marks) = match spans.is_empty() {
                                true => (target_text, target_marks),
                                false => kept
                                    .keep(writes_text, target_kind, target_text, target_marks)
                                    .ok_or_else(|| {
                                        AiNoteError::InvalidOp(format!(
                                            "block {block_id} holds a link to a note you can't see, and this change would change or drop it; Flumen leaves that link as it is, so change only the words before or after it, or use replace"
                                        ))
                                    })?,
                            };
                            tx.replace_block_in_place(ix, target_kind, target_text, target_marks);
                            if let Some(depth) = new_depth
                                && target_kind.is_list()
                            {
                                tx.set_depth(ix, depth.min(crate::document::MAX_DEPTH));
                            }
                            touched_ids.push(block_id);
                        }
                        PageOp::ReplaceText {
                            block_id,
                            find,
                            replace,
                            all,
                        } => {
                            let targets: Vec<usize> = match block_id {
                                Some(id) => {
                                    let Some(ix) = tx.document().index_of(id) else {
                                        return Err(AiNoteError::InvalidOp(format!(
                                            "block {id} isn't in this note; read the note with blocks: true for current block ids"
                                        )));
                                    };
                                    vec![ix]
                                }
                                None => (0..tx.document().iter().len())
                                    .filter(|&ix| !tx.block(ix).kind().is_image())
                                    .collect(),
                            };
                            let place = match block_id {
                                Some(id) => format!("block {id}"),
                                None => "this note".to_owned(),
                            };
                            // Matched in the caller's copy, and quoted from
                            // it: a link to a note it can't see reads there
                            // as it read it, never as the note's title.
                            let mut hits: Vec<(usize, usize)> = Vec::new();
                            let mut shown_at: Vec<(String, usize)> = Vec::new();
                            for &ix in &targets {
                                let (shown, spans) = tx.document().masked_block(ix, &hidden);
                                for (at, _) in shown.match_indices(find.as_str()) {
                                    let over = at..at + find.len();
                                    if spans.iter().any(|s| {
                                        s.shown.start < over.end && over.start < s.shown.end
                                    }) {
                                        return Err(AiNoteError::InvalidOp(format!(
                                            "text {find:?} runs into a link to a note you can't see, in {place}; Flumen leaves that link as it is, so change only the words around it"
                                        )));
                                    }
                                    hits.push((ix, real_offset(&spans, at)));
                                    shown_at.push((shown.clone(), at));
                                }
                            }
                            if hits.is_empty() {
                                return Err(AiNoteError::InvalidOp(format!(
                                    "text {find:?} isn't in {place}"
                                )));
                            }
                            if hits.len() > REPLACE_ALL_MAX {
                                return Err(AiNoteError::InvalidOp(format!(
                                    "text {find:?} is in {place} {} times, and one replace changes at most {REPLACE_ALL_MAX}; make find longer",
                                    hits.len()
                                )));
                            }
                            if hits.len() > 1 && !all {
                                let listed: Vec<String> = hits
                                    .iter()
                                    .zip(&shown_at)
                                    .take(10)
                                    .map(|(&(ix, _), (shown, at))| {
                                        format!(
                                            "{} ({:?})",
                                            tx.block(ix).id(),
                                            snippet(shown, *at, find.len())
                                        )
                                    })
                                    .collect();
                                return Err(AiNoteError::InvalidOp(format!(
                                    "text {find:?} is in {place} {} times: {}; make find longer so it matches once, or send all: true to replace every match",
                                    hits.len(),
                                    listed.join(", ")
                                )));
                            }
                            // Back to front, so each match's offset still holds.
                            for &(ix, at) in hits.iter().rev() {
                                let kind = tx.block(ix).kind();
                                let text = match kind.is_multiline() {
                                    true => replace.replace("\r\n", "\n").replace('\r', "\n"),
                                    false => one_line(&replace),
                                };
                                // Only the part that changes is replaced, so
                                // the ends find and replace share keep their
                                // own marks.
                                let (front, back) = shared_ends(&find, &text);
                                let range = (at + front) as u32..(at + find.len() - back) as u32;
                                let middle = &text[front..text.len() - back];
                                let block_marks = tx.block(ix).marks();
                                if mixed_over(block_marks, range.clone()) {
                                    let id = tx.block(ix).id();
                                    if !mixed_marks.contains(&id) {
                                        mixed_marks.push(id);
                                    }
                                }
                                let marks = marks_over(block_marks, range.clone());
                                if !range.is_empty() {
                                    tx.remove_text(ix, range.clone());
                                }
                                if !middle.is_empty() {
                                    tx.insert_text(ix, range.start, middle, marks);
                                }
                            }
                            replaced += hits.len();
                            for &(ix, _) in &hits {
                                let id = tx.block(ix).id();
                                if !touched_ids.contains(&id) {
                                    touched_ids.push(id);
                                }
                            }
                        }
                        PageOp::RemoveBlock { block_id } => {
                            let Some(ix) = tx.document().index_of(block_id) else {
                                return Err(AiNoteError::InvalidOp(format!(
                                    "block {block_id} isn't in this note; read the note with blocks: true for current block ids"
                                )));
                            };
                            let card = tx.block(ix).kind().card_target();
                            if card.is_some_and(|note| hidden(note).is_some())
                                || !tx.document().masked_block(ix, &hidden).1.is_empty()
                            {
                                return Err(AiNoteError::InvalidOp(format!(
                                    "block {block_id} holds a link to a note you can't see, so Flumen leaves it; remove the words around the link with replace, or ask the user"
                                )));
                            }
                            removed.push((block_id, tx.block(ix).kind()));
                            tx.remove_blocks(ix..ix + 1);
                        }
                    }
                }
                Ok(())
            };

            if let Err(err) = run_ops() {
                tx.rollback();
                return Err(err.in_op(at_op));
            }
            // What the call did as a whole: a block added and then changed
            // was added, and one added and then removed isn't mentioned.
            let mut edits = PageEdits {
                replaced,
                mixed_marks,
                ..PageEdits::default()
            };
            let mut seen = HashSet::new();
            for id in touched_ids {
                if tx.document().index_of(id).is_none() || !seen.insert(id) {
                    continue;
                }
                match before.contains(&id) {
                    true => edits.updated.push(id),
                    false => edits.added.push(id),
                }
            }
            // A page keeps one block, so removing the last leaves an empty
            // paragraph in its place, which the call added too.
            let kept: Vec<BlockId> = tx
                .document()
                .iter()
                .map(|(block, _)| block.id())
                .filter(|id| !before.contains(id) && !seen.contains(id))
                .collect();
            edits.added.extend(kept);
            edits.removed = removed
                .into_iter()
                .filter(|(id, _)| before.contains(id))
                .collect();
            (tx.finish(), edits)
        };

        if let Some(title) = rename {
            self.rename_space(space, title, now);
        }

        if !records.is_empty() {
            let Library {
                spaces,
                documents,
                tasks,
                sink,
                card_study,
                ..
            } = self;
            let loaded = documents
                .get_mut(&space)
                .ok_or(AiNoteError::NeedsDocument(space))?;
            let mut batch = changes(&loaded.document, &records, tasks, now);
            prune_card_study(&loaded.document, &records, card_study, &mut batch);
            touch(spaces, space, now, &mut batch);
            notes::retitle(spaces, &loaded.document, &mut batch);
            sink.persist(batch);
            loaded.history.record(
                &loaded.document,
                records,
                Selected::Nothing,
                Selected::Nothing,
                Class::Standalone,
                now,
            );
            sink.commit_now();
        }
        self.follow_titles(vec![space], now);
        Ok(edits)
    }

    /// The one block of an allowlist-tagged Note Page whose text contains
    /// `find`, so a page op can name a block without a read. Image blocks
    /// aren't searched. No match, or several, is an error that lists them.
    pub fn find_ai_block(
        &self,
        space: SpaceId,
        allowlist_tag: &str,
        find: &str,
    ) -> Result<BlockId, AiNoteError> {
        self.find_block_gated(AiGate::Tag(allowlist_tag), space, find)
    }

    pub(super) fn find_block_gated(
        &self,
        gate: AiGate<'_>,
        space: SpaceId,
        find: &str,
    ) -> Result<BlockId, AiNoteError> {
        if !self.gate_allows(gate, space) {
            return Err(AiNoteError::NotFound);
        }
        if self.spaces.get(&space).map(Space::layout) != Some(Layout::Pages) {
            return Err(AiNoteError::WrongLayout);
        }
        let doc = self
            .documents
            .get(&space)
            .map(|loaded| &loaded.document)
            .ok_or(AiNoteError::NeedsDocument(space))?;
        if find.is_empty() {
            return Err(AiNoteError::InvalidOp("find must not be empty".into()));
        }
        let hits: Vec<(BlockId, String)> = doc
            .iter()
            .filter(|(block, _)| !block.kind().is_image())
            .filter_map(|(block, _)| {
                let at = block.text().find(find)?;
                Some((block.id(), snippet(block.text(), at, find.len())))
            })
            .collect();
        match hits.as_slice() {
            [(id, _)] => Ok(*id),
            [] => Err(AiNoteError::InvalidOp(format!(
                "no block in this note has the text {find:?} (find matches a block's plain text, without Markdown marks such as ## or - [ ]); read the note to see what is there"
            ))),
            _ => {
                let listed: Vec<String> = hits
                    .iter()
                    .take(10)
                    .map(|(id, text)| format!("{id} ({text:?})"))
                    .collect();
                Err(AiNoteError::InvalidOp(format!(
                    "text {find:?} is in {} blocks: {}; make find longer so it names one block, or give the block's id as block",
                    hits.len(),
                    listed.join(", ")
                )))
            }
        }
    }

    /// Applies ink-safe incremental edits to an allowlist-tagged Note Space
    /// (Canvas) in one `Tx` (one `Ctrl+Z` undo step). Existing pen strokes are
    /// never deleted; removing a text box pins its ink to the canvas.
    pub fn apply_ai_canvas_ops(
        &mut self,
        space: SpaceId,
        allowlist_tag: &str,
        rename: Option<&str>,
        ops: CanvasOps,
        measure: MeasureBox<'_>,
        now: Timestamp,
    ) -> Result<UpdatedCanvas, AiNoteError> {
        self.canvas_ops_gated(AiGate::Tag(allowlist_tag), space, rename, ops, measure, now)
    }

    pub(super) fn canvas_ops_gated(
        &mut self,
        gate: AiGate<'_>,
        space: SpaceId,
        rename: Option<&str>,
        ops: CanvasOps,
        measure: MeasureBox<'_>,
        now: Timestamp,
    ) -> Result<UpdatedCanvas, AiNoteError> {
        if !self.gate_allows(gate, space) {
            return Err(AiNoteError::NotFound);
        }
        let layout = self.spaces.get(&space).map(Space::layout);
        if layout != Some(Layout::Canvas) {
            return Err(AiNoteError::WrongLayout);
        }
        if !self.documents.contains_key(&space) {
            return Err(AiNoteError::NeedsDocument(space));
        }
        self.sink.keep_version(space);

        // A box, label, or note card holding a link to a note the caller
        // can't see keeps its text and its link: it read them masked, so
        // text written back would change or drop the link.
        {
            let doc = &self.documents[&space].document;
            let hidden_titles = self.hidden_in(gate, doc);
            let hides = |id: BoxId| {
                doc.box_blocks(id).is_some_and(|run| {
                    run.into_iter().any(|ix| {
                        let hidden = |note: SpaceId| hidden_titles.get(&note).cloned();
                        doc.get(ix)
                            .and_then(|b| b.kind().card_target())
                            .is_some_and(|note| hidden_titles.contains_key(&note))
                            || !doc.masked_block(ix, &hidden).1.is_empty()
                    })
                })
            };
            let refuse = |what: &str, id: &dyn std::fmt::Display| {
                Err(AiNoteError::InvalidOp(format!(
                    "{what} {id} holds a link to a note you can't see, so Flumen leaves its text and that link as they are; change its other fields, or ask the user"
                )))
            };
            for upd in &ops.update_nodes {
                if (upd.markdown.is_some() || upd.card.is_some()) && hides(upd.id) {
                    return refuse("node", &upd.id);
                }
            }
            for id in &ops.remove_nodes {
                if hides(*id) {
                    return refuse("node", id);
                }
            }
            for upd in &ops.update_shapes {
                if upd.label.is_some() && shape_label(doc, upd.id).is_some_and(hides) {
                    return refuse("shape", &upd.id);
                }
            }
            for id in &ops.remove_shapes {
                if shape_label(doc, *id).is_some_and(hides) {
                    return refuse("shape", id);
                }
            }
        }

        validate_canvas_additions(&ops.add_nodes, &ops.add_shapes)?;
        for upd in &ops.update_nodes {
            if let Some(x) = upd.x
                && !within_reach(&[x])
            {
                return Err(AiNoteError::InvalidOp("node x out of range".into()));
            }
            if let Some(y) = upd.y
                && !within_reach(&[y])
            {
                return Err(AiNoteError::InvalidOp("node y out of range".into()));
            }
            if let Some(w) = upd.width
                && !(w.is_finite() && w > 0.0)
            {
                return Err(AiNoteError::InvalidOp("node width must be positive".into()));
            }
            if let Some(Some(h)) = upd.height
                && !(h.is_finite() && h > 0.0)
            {
                return Err(AiNoteError::InvalidOp(
                    "node height must be positive, or null to fit its text".into(),
                ));
            }
        }
        for upd in &ops.update_shapes {
            if let Some(x) = upd.x
                && !within_reach(&[x])
            {
                return Err(AiNoteError::InvalidOp("shape x out of range".into()));
            }
            if let Some(y) = upd.y
                && !within_reach(&[y])
            {
                return Err(AiNoteError::InvalidOp("shape y out of range".into()));
            }
            if let Some(w) = upd.width
                && (!w.is_finite() || w < crate::shape::MIN_SHAPE)
            {
                return Err(AiNoteError::InvalidOp("shape width too small".into()));
            }
            if let Some(h) = upd.height
                && (!h.is_finite() || h < crate::shape::MIN_SHAPE)
            {
                return Err(AiNoteError::InvalidOp("shape height too small".into()));
            }
            if let Some(a) = upd.angle
                && !a.is_finite()
            {
                return Err(AiNoteError::InvalidOp("shape angle not finite".into()));
            }
        }

        let (records, updated) = {
            let loaded = self
                .documents
                .get_mut(&space)
                .ok_or(AiNoteError::NeedsDocument(space))?;
            let mut tx = Tx::new(&mut loaded.document, now);

            let run_canvas_ops = |tx: &mut Tx<'_>| -> Result<UpdatedCanvas, AiNoteError> {
                // Every id named for removal must be in the note as the call
                // finds it, so a stale or wrong id fails the call instead of
                // passing as done. One that goes with something removed
                // earlier in the call (a shape's label, a line) is fine.
                for cid in &ops.remove_edges {
                    if tx.document().connection(*cid).is_none() {
                        return Err(missing("edge", &cid.to_string(), tx.document()));
                    }
                }
                for sid in &ops.remove_shapes {
                    if tx.document().shape(*sid).is_none() {
                        return Err(missing("shape", &sid.to_string(), tx.document()));
                    }
                }
                for bid in &ops.remove_nodes {
                    if tx.document().textbox(*bid).is_none() {
                        return Err(missing("node", &bid.to_string(), tx.document()));
                    }
                }

                // 1. Removals first (edges -> shapes -> boxes, pinning any ink on
                // removed boxes), noting what each takes with it.
                let mut removed = Removed::default();
                for cid in ops.remove_edges {
                    if tx.document().connection(cid).is_some() {
                        tx.remove_connection(cid);
                        removed.edges.push(cid);
                    }
                }
                for sid in ops.remove_shapes {
                    if tx.document().shape(sid).is_some() {
                        // A label goes with its shape, and so do the lines
                        // that end on either.
                        let label = shape_label(tx.document(), sid);
                        removed.edges.extend(lines_ending(tx.document(), |line| {
                            line.touches_shape(sid) || label.is_some_and(|l| line.touches(l))
                        }));
                        if let Some(label) = label {
                            tx.remove_box_pinning_ink(label);
                            removed.label_nodes.push(label);
                        }
                        tx.remove_shape(sid);
                        removed.shapes.push(sid);
                    }
                }
                for bid in ops.remove_nodes {
                    if tx.document().textbox(bid).is_some() {
                        removed
                            .edges
                            .extend(lines_ending(tx.document(), |line| line.touches(bid)));
                        tx.remove_box_pinning_ink(bid);
                        removed.nodes.push(bid);
                    }
                }

                // 2. Updates on existing boxes and shapes.
                let mut layers: Vec<(Layered, CanvasLayer)> = vec![];
                let mut labels: Vec<(ShapeId, BoxId)> = vec![];
                for upd in ops.update_nodes {
                    let Some(existing) = tx.document().textbox(upd.id).cloned() else {
                        return Err(missing("node", &upd.id.to_string(), tx.document()));
                    };
                    if let Some(layer) = upd.layer {
                        layers.push((Layered::Box(upd.id), layer));
                    }
                    let lone = tx
                        .document()
                        .box_blocks(upd.id)
                        .and_then(|r| tx.document().get(r.start).map(crate::Block::kind))
                        .filter(|kind| kind.is_lone());
                    if upd.markdown.is_some() {
                        match lone {
                            Some(kind) if kind.is_image() => {
                                return Err(AiNoteError::InvalidOp(format!(
                                    "cannot edit text of image node {}",
                                    upd.id
                                )));
                            }
                            Some(_) => {
                                return Err(AiNoteError::InvalidOp(format!(
                                    "node {} is a card; give it note, or url and title",
                                    upd.id
                                )));
                            }
                            None => {}
                        }
                    }
                    if let Some(card) = &upd.card {
                        // A change to a link card keeps what it leaves out.
                        let card = match (card, lone) {
                            (NodeCard::LinkChange { url, title }, Some(BlockKind::LinkCard)) => {
                                let block = tx
                                    .document()
                                    .box_blocks(upd.id)
                                    .and_then(|run| tx.document().get(run.start));
                                let url = url
                                    .clone()
                                    .or_else(|| block.and_then(|b| crate::WebUrl::parse(b.url()?)));
                                let title = title.clone().unwrap_or_else(|| {
                                    block.map_or(String::new(), |b| b.text().to_owned())
                                });
                                let Some(url) = url else {
                                    return Err(AiNoteError::InvalidOp(format!(
                                        "node {}: give url, as its address isn't one a link card opens",
                                        upd.id
                                    )));
                                };
                                crate::NewCard::Link { url, title }
                            }
                            (NodeCard::LinkChange { .. }, _) => {
                                return Err(AiNoteError::InvalidOp(format!(
                                    "node {}: url and title are for link cards",
                                    upd.id
                                )));
                            }
                            (card, _) => card.new_card().ok_or_else(unresolved_card)?,
                        };
                        let fits = matches!(
                            (&card, lone),
                            (
                                crate::NewCard::Note { .. },
                                Some(BlockKind::NoteCard { .. })
                            ) | (crate::NewCard::Link { .. }, Some(BlockKind::LinkCard))
                        );
                        if !fits {
                            let what = match card {
                                crate::NewCard::Note { .. } => "note is for note cards",
                                crate::NewCard::Link { .. } => "url and title are for link cards",
                            };
                            return Err(AiNoteError::InvalidOp(format!("node {}: {what}", upd.id)));
                        }
                        if let crate::NewCard::Note { target, .. } = &card
                            && *target == tx.document().space()
                        {
                            return Err(AiNoteError::InvalidOp(
                                "a note card can't show its own note".into(),
                            ));
                        }
                        tx.set_card(upd.id, card.copied(now));
                    }
                    // What a read gave as its height, before this call changes it.
                    let read = shown_height(tx.document(), upd.id, measure);
                    let orig = existing.origin();
                    let new_origin = [upd.x.unwrap_or(orig[0]), upd.y.unwrap_or(orig[1])];
                    if new_origin != orig {
                        tx.move_box(upd.id, new_origin);
                    }
                    if let Some(width) = upd.width {
                        tx.resize_box(upd.id, width, None);
                    }
                    if let Some(border) = upd.border {
                        tx.set_border(upd.id, border);
                    }
                    if let Some(fill) = upd.fill {
                        tx.set_box_fill(upd.id, fill);
                    }
                    if let Some(md) = upd.markdown {
                        let copies = canvas_markdown_to_copies(&md, now);
                        tx.replace_box_blocks(upd.id, copies);
                    }
                    if let Some(color) = upd.card_color {
                        let cards: Vec<usize> = tx
                            .document()
                            .box_blocks(upd.id)
                            .map(|run| {
                                run.filter(|ix| {
                                    tx.document()
                                        .get(*ix)
                                        .is_some_and(|b| b.kind() == BlockKind::Card)
                                })
                                .collect()
                            })
                            .unwrap_or_default();
                        if cards.is_empty() {
                            return Err(AiNoteError::InvalidOp(format!(
                                "node {} holds no flashcard; cardColor is a flashcard's colour",
                                upd.id
                            )));
                        }
                        for ix in cards {
                            tx.set_color(ix, color);
                        }
                    }
                    if let Some(alt) = upd.alt {
                        let image = tx
                            .document()
                            .box_blocks(upd.id)
                            .map(|run| run.start)
                            .filter(|ix| tx.block(*ix).kind().is_image());
                        let Some(ix) = image else {
                            return Err(AiNoteError::InvalidOp(format!(
                                "node {} holds text; alt is for image nodes",
                                upd.id
                            )));
                        };
                        tx.set_alt(ix, &alt);
                    }
                    // Its least height last, against the text it has now.
                    if let Some(height) = upd.height
                        && let Some(least) =
                            least_height(tx.document(), upd.id, height, read, measure)
                    {
                        let width = tx
                            .document()
                            .textbox(upd.id)
                            .map_or(existing.width(), TextBox::width);
                        tx.resize_box(upd.id, width, Some(least));
                    }
                }
                for upd in ops.update_shapes {
                    let Some(existing) = tx.document().shape(upd.id).cloned() else {
                        return Err(missing("shape", &upd.id.to_string(), tx.document()));
                    };
                    if let Some(layer) = upd.layer {
                        layers.push((Layered::Drawn(Held::Shape(upd.id)), layer));
                    }
                    let anchor_origin = match existing.anchor() {
                        InkAnchor::Canvas { origin } => origin,
                        _ => [0., 0.],
                    };
                    let cur_x = anchor_origin[0] + existing.at()[0];
                    let cur_y = anchor_origin[1] + existing.at()[1];
                    let next_at = [upd.x.unwrap_or(cur_x), upd.y.unwrap_or(cur_y)];
                    let next_size = [
                        upd.width.unwrap_or(existing.size()[0]),
                        upd.height.unwrap_or(existing.size()[1]),
                    ];
                    let next_angle = upd.angle.unwrap_or(existing.angle());
                    let next_anchor = InkAnchor::Canvas { origin: [0., 0.] };
                    check_box(next_anchor, next_at, next_size, next_angle).map_err(|e| {
                        AiNoteError::InvalidOp(format!("invalid shape geometry: {e:?}"))
                    })?;
                    let label = shape_label(tx.document(), upd.id);
                    // Where the label sat, so a moved or resized shape keeps it
                    // in the same place on it.
                    let was_at = label.map(|id| label_at(tx.document(), upd.id, id, measure));
                    tx.place_shape(upd.id, next_anchor, next_at, next_size, next_angle);
                    if let Some(patch) = upd.look {
                        let merged = patch.apply(existing.look());
                        tx.set_shape_look(upd.id, merged);
                    }
                    if let Some(title) = &upd.title {
                        if !existing.kind().is_frame() {
                            return Err(AiNoteError::InvalidOp(format!(
                                "shape {} is a {}, and only a frame has a title; give it a label",
                                upd.id,
                                existing.kind().key()
                            )));
                        }
                        tx.set_shape_title(upd.id, title);
                    }
                    match (upd.label, label) {
                        (Some(new), label) if new.markdown.trim().is_empty() => {
                            if let Some(label) = label {
                                tx.remove_box_pinning_ink(label);
                            }
                        }
                        (Some(new), label) => {
                            let copies = canvas_markdown_to_copies(&new.markdown, now);
                            let id =
                                place_label(tx, upd.id, label, Some(copies), new.at, measure, true);
                            labels.extend(id.map(|id| (upd.id, id)));
                        }
                        (None, Some(label)) => {
                            // Only a new size grows the shape to its label:
                            // a colour or a move keeps the size the user
                            // gave it.
                            let resized = upd.width.is_some() || upd.height.is_some();
                            let at = was_at.unwrap_or_default();
                            place_label(tx, upd.id, Some(label), None, at, measure, resized);
                            labels.push((upd.id, label));
                        }
                        (None, None) => {}
                    }
                }
                // 3. Additions (nodes, shapes, edges that may reference either
                // existing or newly added items), then edge updates, which
                // may move an end onto a node or shape just added.
                let additions = (ops.add_nodes, ops.add_shapes, ops.add_edges);
                let added = apply_canvas_additions(tx, additions, measure, now)?;
                layers.extend(added.layers.iter().copied());
                labels.extend(added.labels.iter().copied());
                for upd in ops.update_edges {
                    let Some(current) = tx.document().connection(upd.id).cloned() else {
                        return Err(missing("edge", &upd.id.to_string(), tx.document()));
                    };
                    if let Some(layer) = upd.layer {
                        layers.push((Layered::Drawn(Held::Line(upd.id)), layer));
                    }
                    let moves = upd.from.is_some()
                        || upd.to.is_some()
                        || upd.from_side.is_some()
                        || upd.to_side.is_some();
                    if moves {
                        let origin = match current.anchor() {
                            InkAnchor::Canvas { origin } => origin,
                            _ => {
                                return Err(AiNoteError::InvalidOp(format!(
                                    "edge {} sits in a node's text, so its ends can't move; remove it and add a new one",
                                    upd.id
                                )));
                            }
                        };
                        // Free ends are kept from the canvas's corner once
                        // the line is anchored there.
                        let lifted = |at: EndAt| match at {
                            EndAt::Free { at } => EndAt::Free {
                                at: [at[0] + origin[0], at[1] + origin[1]],
                            },
                            other => other,
                        };
                        let doc = tx.document();
                        let end = |spec: &Option<CanvasEdgeEndSpec>,
                                   side: Option<BoxSide>,
                                   now_at: EndAt|
                         -> Result<EndAt, AiNoteError> {
                            // A new target without a side keeps the side the
                            // end had.
                            let had = match now_at {
                                EndAt::Box { side, .. } | EndAt::Shape { side, .. } => Some(side),
                                EndAt::Free { .. } => None,
                            };
                            let (at, side) = match spec {
                                Some(spec) => (
                                    resolve_edge_end(doc, spec, &added.node_map, &added.shape_map)?,
                                    side.or(had),
                                ),
                                None => (lifted(now_at), side),
                            };
                            Ok(match (at, side) {
                                (EndAt::Box { textbox, .. }, Some(side)) => {
                                    EndAt::Box { textbox, side }
                                }
                                (EndAt::Shape { shape, .. }, Some(side)) => {
                                    EndAt::Shape { shape, side }
                                }
                                (at, _) => at,
                            })
                        };
                        let from = end(&upd.from, upd.from_side, current.from().at)?;
                        let to = end(&upd.to, upd.to_side, current.to().at)?;
                        let same = match (from, to) {
                            (EndAt::Box { textbox: a, .. }, EndAt::Box { textbox: b, .. }) => {
                                a == b
                            }
                            (EndAt::Shape { shape: a, .. }, EndAt::Shape { shape: b, .. }) => {
                                a == b
                            }
                            _ => false,
                        };
                        if same {
                            return Err(AiNoteError::InvalidOp(
                                "edge cannot connect a box or shape to itself".into(),
                            ));
                        }
                        let anchor = InkAnchor::Canvas { origin: [0., 0.] };
                        tx.place_line(upd.id, anchor, (from, to), current.bend());
                    }
                    if let Some(patch) = upd.look {
                        tx.edit_line(upd.id, |line| line.set_look(patch.apply(line.look())));
                    }
                    if let Some(label) = upd.label {
                        tx.change_connection(upd.id, &ConnectionChange::Label(label));
                    }
                    if let Some(tint) = upd.tint {
                        tx.change_connection(upd.id, &ConnectionChange::Tint(tint));
                    }
                    if (upd.from_head.is_some() || upd.to_head.is_some())
                        && let Some(cur) = tx.document().connection(upd.id)
                    {
                        let from = upd.from_head.unwrap_or(cur.from().head);
                        let to = upd.to_head.unwrap_or(cur.to().head);
                        tx.change_connection(upd.id, &ConnectionChange::Heads { from, to });
                    }
                    if let Some(line) = upd.line {
                        tx.edit_line(upd.id, |c| c.set_line(line));
                    }
                }
                apply_layers(tx, &layers);
                Ok(UpdatedCanvas {
                    added_nodes: added.nodes,
                    added_shapes: added.shapes,
                    added_edges: added.edges,
                    shape_labels: labels,
                    removed,
                })
            };

            let updated = match run_canvas_ops(&mut tx) {
                Ok(u) => u,
                Err(err) => {
                    tx.rollback();
                    return Err(err);
                }
            };
            (tx.finish(), updated)
        };

        if let Some(title) = rename {
            self.rename_space(space, title, now);
        }

        if !records.is_empty() {
            let Library {
                spaces,
                documents,
                tasks,
                sink,
                card_study,
                ..
            } = self;
            let loaded = documents
                .get_mut(&space)
                .ok_or(AiNoteError::NeedsDocument(space))?;
            let mut batch = changes(&loaded.document, &records, tasks, now);
            prune_card_study(&loaded.document, &records, card_study, &mut batch);
            touch(spaces, space, now, &mut batch);
            notes::retitle(spaces, &loaded.document, &mut batch);
            sink.persist(batch);
            loaded.history.record(
                &loaded.document,
                records,
                Selected::Nothing,
                Selected::Nothing,
                Class::Standalone,
                now,
            );
            sink.commit_now();
        }
        // A new first text renames a note named by it: the links to it take
        // the name now, inside this call, as a page edit's do.
        self.follow_titles(vec![space], now);
        Ok(updated)
    }

    /// Appends flashcards to an allowlist-tagged Note Page or Note Space,
    /// returning the new card `BlockId`s. Full `Ctrl+Z` undo.
    pub fn add_ai_flashcards(
        &mut self,
        space: SpaceId,
        allowlist_tag: &str,
        cards: Vec<(String, Marks)>,
        now: Timestamp,
    ) -> Result<AddedCards, AiNoteError> {
        self.flashcards_gated(AiGate::Tag(allowlist_tag), space, cards, now)
    }

    pub(super) fn flashcards_gated(
        &mut self,
        gate: AiGate<'_>,
        space: SpaceId,
        cards: Vec<(String, Marks)>,
        now: Timestamp,
    ) -> Result<AddedCards, AiNoteError> {
        if !self.gate_allows(gate, space) {
            return Err(AiNoteError::NotFound);
        }
        let layout = self.spaces.get(&space).map(Space::layout);
        if !matches!(layout, Some(Layout::Pages | Layout::Canvas)) {
            return Err(AiNoteError::WrongLayout);
        }
        if !self.documents.contains_key(&space) {
            return Err(AiNoteError::NeedsDocument(space));
        }
        self.sink.keep_version(space);
        let copies: Vec<Copied> = cards
            .into_iter()
            .filter(|(text, _)| !text.trim().is_empty())
            .map(|(text, marks)| Copied::with_marks(BlockKind::Card, text, marks, now))
            .collect();
        if copies.is_empty() {
            return Ok(AddedCards::default());
        }

        let Library {
            spaces,
            documents,
            tasks,
            sink,
            ..
        } = self;
        let loaded = documents
            .get_mut(&space)
            .ok_or(AiNoteError::NeedsDocument(space))?;
        let mut node = None;
        let origin = match loaded.document.layout() {
            Layout::Pages => None,
            Layout::Canvas => Some(loaded.document.beside_everything()),
            Layout::Pdf => return Err(AiNoteError::WrongLayout),
        };
        let mut tx = Tx::new(&mut loaded.document, now);
        let block_ids = match origin {
            None => {
                let range = tx.append_filling(copies);
                range.map(|ix| tx.block(ix).id()).collect()
            }
            Some(origin) => {
                let box_id = tx.add_box_with_width(origin, crate::TextBox::NEW_WIDTH, None, copies);
                let at = tx
                    .document()
                    .textbox(box_id)
                    .map_or(origin, TextBox::origin);
                node = Some((box_id, at));
                tx.document()
                    .box_blocks(box_id)
                    .map(|r| r.map(|ix| tx.block(ix).id()).collect())
                    .unwrap_or_default()
            }
        };
        let records = tx.finish();
        if !records.is_empty() {
            let mut batch = changes(&loaded.document, &records, tasks, now);
            touch(spaces, space, now, &mut batch);
            notes::retitle(spaces, &loaded.document, &mut batch);
            sink.persist(batch);
            loaded.history.record(
                &loaded.document,
                records,
                Selected::Nothing,
                Selected::Nothing,
                Class::Standalone,
                now,
            );
            sink.commit_now();
        }
        self.follow_titles(vec![space], now);
        Ok(AddedCards {
            blocks: block_ids,
            node,
        })
    }

    pub(super) fn apply_ai_tags(
        &mut self,
        space: SpaceId,
        allow_name: &TagName,
        extra_tags: &[TagName],
        now: Timestamp,
        batch: &mut Vec<Change>,
    ) {
        let mut all_names = Vec::with_capacity(1 + extra_tags.len());
        all_names.push(allow_name.clone());
        for extra in extra_tags {
            if extra.key() != allow_name.key() {
                all_names.push(extra.clone());
            }
        }
        for name in all_names {
            let tag_id = match self.tags.find(&name.key()) {
                Some(id) => id,
                None => {
                    let tag = Tag::new(name, now);
                    self.tags.insert(tag.clone());
                    batch.push(Change::Tag(tag.clone()));
                    tag.id()
                }
            };
            self.change(space, batch, |s| s.add_tag(tag_id));
        }
    }
}

/// Normalizes an allowlist tag string (strips leading `#`, trims whitespace).
pub fn parse_allowlist_tag(raw: &str) -> Option<TagName> {
    let stripped = raw.trim().trim_start_matches('#');
    TagName::parse(stripped).ok()
}

/// Parsed blocks as copies to write, images with their alt text.
fn copies_of(blocks: Vec<ParsedBlock>, now: Timestamp) -> Vec<Copied> {
    blocks
        .into_iter()
        .map(|b| match b.kind.is_image() {
            true => Copied::image(b.kind, &b.alt, now),
            false => Copied::with_marks(b.kind, b.text, b.marks, now)
                .with_depth(b.depth)
                .with_color(b.color),
        })
        .collect()
}

/// Code as a code block holds it: line endings made `\n`, and a fence the
/// caller wrapped it in taken off.
fn raw_code(md: &str) -> String {
    let clean = md.replace("\r\n", "\n").replace('\r', "\n");
    let body = clean.trim_matches('\n');
    let (first, rest) = body.split_once('\n').unwrap_or((body, ""));
    let fence = first.trim_start();
    let Some(ch) = fence.chars().next().filter(|c| matches!(c, '`' | '~')) else {
        return clean;
    };
    let len = fence.chars().take_while(|c| *c == ch).count();
    if len < 3 {
        return clean;
    }
    let (inner, last) = rest.rsplit_once('\n').unwrap_or(("", rest));
    let closes = last.trim().len() >= len && last.trim().chars().all(|c| c == ch);
    match closes {
        true => inner.to_owned(),
        false => rest.to_owned(),
    }
}

/// `text` on one line: line breaks and tabs become spaces, other control
/// characters go.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\n' | '\r' | '\t' => ' ',
            c => c,
        })
        .filter(|c| !c.is_control())
        .collect()
}

/// The marks text replacing `range` takes: the range's own when they are
/// the same all through it, else those it would inherit at its start.
fn marks_over(marks: &Marks, range: std::ops::Range<u32>) -> MarkSet {
    let mut sets = marks
        .runs()
        .filter(|(run, _)| run.start < range.end && range.start < run.end)
        .map(|(_, set)| set);
    match sets.next() {
        Some(first) if sets.all(|set| set == first) => first,
        _ => marks.inherited_at(range.start),
    }
}

/// Whether `range` covers text with different marks.
fn mixed_over(marks: &Marks, range: std::ops::Range<u32>) -> bool {
    let mut sets = marks
        .runs()
        .filter(|(run, _)| run.start < range.end && range.start < run.end)
        .map(|(_, set)| set);
    sets.next()
        .is_some_and(|first| !sets.all(|set| set == first))
}

/// How many bytes `a` and `b` share at the front and then at the back, on
/// character boundaries, without the two overlapping.
fn shared_ends(a: &str, b: &str) -> (usize, usize) {
    let front: usize = a
        .chars()
        .zip(b.chars())
        .take_while(|(x, y)| x == y)
        .map(|(x, _)| x.len_utf8())
        .sum();
    let back: usize = a[front..]
        .chars()
        .rev()
        .zip(b[front..].chars().rev())
        .take_while(|(x, y)| x == y)
        .map(|(x, _)| x.len_utf8())
        .sum();
    (front, back)
}

/// About 30 characters of `text` around the match at `at`.
/// Where offset `at` of a block's masked copy (`Document::masked_block`)
/// falls in its own text, for an offset outside every hidden link.
fn real_offset(spans: &[crate::document::HiddenLink], at: usize) -> usize {
    let mut real = at;
    for span in spans.iter().filter(|span| span.shown.end <= at) {
        real = real + span.real.len() - span.shown.len();
    }
    real
}

/// A block holding links to notes the caller can't see, as it is and as
/// the caller read it, for a change written against that copy.
struct KeptLinks<'a> {
    /// The caller's copy of its text.
    shown: &'a str,
    spans: &'a [crate::document::HiddenLink],
    text: &'a str,
    marks: &'a Marks,
}

impl KeptLinks<'_> {
    /// The block's text and marks after a change that gives it `text` and
    /// `marks` as `kind`, each hidden link kept exactly, at its place:
    /// `None` when the change would change or drop one. Text the caller
    /// wrote (`written`) is in its copy, so it may change only what lies
    /// wholly before or after every such link, which takes its own marks
    /// again; a change of kind alone must leave each link's words and mark
    /// as they are.
    fn keep(
        &self,
        written: bool,
        kind: BlockKind,
        text: String,
        marks: Marks,
    ) -> Option<(String, Marks)> {
        if kind.is_code() {
            return None;
        }
        if !written {
            let kept = self.spans.iter().all(|span| {
                text.get(span.real.clone()) == self.text.get(span.real.clone())
                    && marks.links().iter().any(|link| {
                        link.target == LinkTarget::Note(span.note)
                            && link.start as usize == span.real.start
                            && link.end as usize == span.real.end
                    })
            });
            return kept.then_some((text, marks));
        }
        // The same text as the copy: only its kind changes.
        if text == self.shown {
            return Some((self.text.to_owned(), self.marks.clone()));
        }
        // The part of the copy the change replaced, found from both ends.
        let (old, new) = (self.shown.as_bytes(), text.as_bytes());
        let mut front = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        while !self.shown.is_char_boundary(front) || !text.is_char_boundary(front) {
            front -= 1;
        }
        let most = old.len().min(new.len()) - front;
        let mut back = old
            .iter()
            .rev()
            .zip(new.iter().rev())
            .take(most)
            .take_while(|(a, b)| a == b)
            .count();
        while !self.shown.is_char_boundary(old.len() - back)
            || !text.is_char_boundary(new.len() - back)
        {
            back -= 1;
        }
        let changed = front..old.len() - back;
        // A change in or touching what stands for a link changes the link.
        if self
            .spans
            .iter()
            .any(|span| span.shown.start <= changed.end && changed.start <= span.shown.end)
        {
            return None;
        }
        let real_front = real_offset(self.spans, changed.start);
        let real_back = real_offset(self.spans, changed.end);
        let mut out = self.text[..real_front].to_owned();
        out.push_str(&text[front..new.len() - back]);
        out.push_str(&self.text[real_back..]);
        let mut kept = self.marks.slice(0..real_front as u32);
        kept.append(marks.slice(front as u32..(new.len() - back) as u32));
        kept.append(self.marks.slice(real_back as u32..self.text.len() as u32));
        Some((out, kept))
    }
}

fn snippet(text: &str, at: usize, len: usize) -> String {
    let start = text[..at]
        .char_indices()
        .rev()
        .nth(14)
        .map_or(0, |(ix, _)| ix);
    let end = text[at + len..]
        .char_indices()
        .nth(15)
        .map_or(text.len(), |(ix, _)| at + len + ix);
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.push_str(&text[start..end]);
    if end < text.len() {
        out.push('…');
    }
    out
}

/// A block kind as the AI apps' tools name it.
fn kind_name(kind: BlockKind) -> &'static str {
    match kind {
        BlockKind::Paragraph => "paragraph",
        BlockKind::Heading(HeadingLevel::One) => "heading1",
        BlockKind::Heading(HeadingLevel::Two) => "heading2",
        BlockKind::Heading(HeadingLevel::Three) => "heading3",
        BlockKind::Bulleted => "bulleted",
        BlockKind::Numbered => "numbered",
        BlockKind::Check { .. } => "check",
        BlockKind::Code(_) => "code",
        BlockKind::Card => "card",
        BlockKind::Quote => "quote",
        BlockKind::Divider => "divider",
        BlockKind::Callout(_) => "callout",
        BlockKind::Table(_) => "table",
        BlockKind::Image { .. } => "image",
        BlockKind::NoteCard { .. } => "note card",
        BlockKind::LinkCard => "link card",
    }
}

fn article(word: &str) -> &'static str {
    match word.starts_with(['a', 'e', 'i', 'o', 'u']) {
        true => "an",
        false => "a",
    }
}

fn markdown_to_copies(
    markdown: &str,
    resolve: &dyn Fn(&str) -> Option<SpaceId>,
    now: Timestamp,
) -> Vec<Copied> {
    let mut blocks = parse_markdown(markdown);
    link_note_titles(&mut blocks, resolve);
    blocks
        .into_iter()
        .map(|b| Copied::with_marks(b.kind, b.text, b.marks, now).with_depth(b.depth))
        .collect()
}

/// How deep one list line's Markdown puts block `ix`, by how far it is
/// indented under the list lines above it, as a read writes them: under
/// a bullet two spaces, under `1. ` three, and so on down. `None`, to keep
/// the depth it has, when the line isn't indented.
fn list_depth(doc: &Document, ix: usize, markdown: &str) -> Option<u8> {
    let line = markdown
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");
    let indent: usize = line
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum();
    if indent == 0 {
        return None;
    }
    let textbox = doc.get(ix)?.textbox();
    let mut start = ix;
    while let Some(above) = start.checked_sub(1).and_then(|k| doc.get(k))
        && above.kind().is_list()
        && above.textbox() == textbox
    {
        start -= 1;
    }
    Some(crate::export::depth_at_indent(
        (start..ix).filter_map(|k| doc.get(k)),
        indent,
    ))
}

fn canvas_markdown_to_copies(markdown: &str, now: Timestamp) -> Vec<Copied> {
    linked_canvas_copies(markdown, &|_| None, now)
}

/// The note a `[[Title]]` in an import names, if any.
pub(super) type Resolve<'a> = &'a dyn Fn(&str) -> Option<SpaceId>;

/// A box's Markdown as copies, each `[[Title]]` that `resolve` names a link
/// to that note.
fn linked_canvas_copies(markdown: &str, resolve: Resolve<'_>, now: Timestamp) -> Vec<Copied> {
    let mut blocks = parse_canvas_markdown(markdown);
    link_note_titles(&mut blocks, resolve);
    blocks
        .into_iter()
        .map(|b| Copied::with_marks(b.kind, b.text, b.marks, now).with_depth(b.depth))
        .collect()
}

fn parse_card_inline(raw: &str) -> (String, Marks) {
    let mut full_text = String::new();
    let mut spans = Vec::new();
    let mut links = Vec::new();
    for (idx, line) in raw.split('\n').enumerate() {
        if idx > 0 {
            full_text.push('\n');
        }
        let base = full_text.len() as u32;
        let (t, m) = parse_inline_markdown(line);
        full_text.push_str(&t);
        for span in m.spans() {
            spans.push(crate::marks::MarkSpan {
                start: base + span.start,
                end: base + span.end,
                mark: span.mark,
            });
        }
        links.extend(m.links().iter().map(|link| crate::marks::LinkSpan {
            start: base + link.start,
            end: base + link.end,
            target: link.target.clone(),
        }));
    }
    let marks = Marks::from_spans(&full_text, &spans)
        .and_then(|marks| marks.with_links(&full_text, links))
        .unwrap_or_else(|_| Marks::plain(full_text.len() as u32));
    (full_text, marks)
}

/// How tall box `id` shows, as a read gives a node's height: its text or its
/// least height, whichever is taller, and its frame's padding.
fn shown_height(doc: &Document, id: BoxId, measure: MeasureBox<'_>) -> f32 {
    let kept = doc.textbox(id).and_then(TextBox::min_height).unwrap_or(0.);
    let [_, text] = measure(doc, id);
    text.max(kept) + doc.box_pad(id)[1] * 2.
}

/// What a node's `height` changes about box `id`'s least height, counted
/// as a read gives a node's height: its frame, padding and all. `None`
/// changes nothing: a height within a unit of `read`, what a read gave
/// before the call changed the box, as a node copied back gives even with
/// new text, or one no taller than its text when it keeps none.
/// `Some(None)` lets its text alone set its height again, for `null` or a
/// height its text already fills; `Some(Some(h))` keeps `h` for its text.
fn least_height(
    doc: &Document,
    id: BoxId,
    height: Option<f32>,
    read: f32,
    measure: MeasureBox<'_>,
) -> Option<Option<f32>> {
    let kept = doc.textbox(id)?.min_height();
    let Some(h) = height else {
        return kept.map(|_| None);
    };
    // A flashcard, code, or an image alone is its own frame and keeps the
    // height it has, so a least height on it would be kept for nothing.
    if doc.box_holds(id) != crate::BoxHolds::Text {
        return kept.map(|_| None);
    }
    let [_, pad] = doc.box_pad(id);
    let [_, text] = measure(doc, id);
    if (h - read).abs() <= 1. {
        return None;
    }
    let least = h - pad * 2.;
    match least > text + 1. {
        true => Some(Some(least)),
        false => kept.map(|_| None),
    }
}

fn validate_canvas_additions(
    nodes: &[CanvasNodeSpec],
    shapes: &[CanvasShapeSpec],
) -> Result<(), AiNoteError> {
    for node in nodes {
        if !within_reach(&[node.x, node.y]) || !(node.width.is_finite() && node.width > 0.0) {
            return Err(AiNoteError::InvalidOp(
                "node coordinates or width out of range".into(),
            ));
        }
        if node.height.is_some_and(|h| !(h.is_finite() && h > 0.0)) {
            return Err(AiNoteError::InvalidOp(
                "node height must be positive".into(),
            ));
        }
    }
    for shape in shapes {
        check_box(
            InkAnchor::Canvas { origin: [0., 0.] },
            [shape.x, shape.y],
            [shape.width, shape.height],
            shape.angle,
        )
        .map_err(|e| AiNoteError::InvalidOp(format!("invalid shape geometry: {e:?}")))?;
    }
    Ok(())
}

/// Why a note card's node can't be made: its note was never looked up.
fn unresolved_card() -> AiNoteError {
    AiNoteError::InvalidOp("a note card's note wasn't looked up".into())
}

/// What one call added, by the keys the caller gave, and where the caller
/// asked for any of it to go in the paint order.
pub(super) struct CanvasAdded {
    nodes: Vec<(Option<String>, BoxId)>,
    shapes: Vec<(Option<String>, ShapeId)>,
    edges: Vec<(Option<String>, ConnectionId)>,
    node_map: HashMap<String, BoxId>,
    shape_map: HashMap<String, ShapeId>,
    layers: Vec<(Layered, CanvasLayer)>,
    labels: Vec<(ShapeId, BoxId)>,
}

/// The nodes, shapes, and edges one call adds.
type Additions = (
    Vec<CanvasNodeSpec>,
    Vec<CanvasShapeSpec>,
    Vec<CanvasEdgeSpec>,
);

/// Adds the nodes, shapes, and edges of one call above everything already
/// there: the shapes lowest, then the edges, then the nodes, then the
/// shapes' labels, so text paints over a band or frame drawn around it and
/// over the lines that reach it.
fn apply_canvas_additions(
    tx: &mut Tx<'_>,
    additions: Additions,
    measure: MeasureBox<'_>,
    now: Timestamp,
) -> Result<CanvasAdded, AiNoteError> {
    apply_linked_additions(tx, additions, measure, &|_| None, now)
}

/// A note space's document built from a spec, not yet held: the document,
/// what built it, and what each key of the spec became.
pub(super) type BuiltCanvas = (Loaded, crate::document::Records, CanvasAdded);

impl<P: Persist> Library<P> {
    /// Holds a document built away from the library, `page_document`'s or
    /// `canvas_document`'s, as one undo step made by `records`, and adds
    /// the changes that store it to `batch`.
    pub(super) fn hold_document(
        &mut self,
        mut loaded: Loaded,
        records: crate::document::Records,
        now: Timestamp,
        batch: &mut Vec<Change>,
    ) {
        if !records.is_empty() {
            batch.extend(changes(&loaded.document, &records, &mut self.tasks, now));
            notes::retitle(&mut self.spaces, &loaded.document, batch);
            loaded.history.record(
                &loaded.document,
                records,
                Selected::Nothing,
                Selected::Nothing,
                Class::Standalone,
                now,
            );
        }
        self.documents.insert(loaded.document.space(), loaded);
    }
}

/// Builds note page `id`'s document of `blocks`, as `fill_page` fills one,
/// without the library, so it can be built on any thread. Nothing is held.
pub(super) fn page_document(
    id: SpaceId,
    blocks: Vec<ParsedBlock>,
    now: Timestamp,
) -> (Loaded, crate::document::Records) {
    let copies = copies_of(blocks, now);
    let mut loaded = Loaded::new(Document::new(id, Layout::Pages));
    if copies.is_empty() {
        return (loaded, vec![]);
    }
    let mut tx = Tx::new(&mut loaded.document, now);
    tx.append_filling(copies);
    let records = tx.finish();
    (loaded, records)
}

/// Builds note space `id`'s document from `spec`, each `[[Title]]` in its
/// text that `resolve` names a link, and each frame keyed in `frames` given
/// its title. Nothing is held; a refused spec builds nothing.
pub(super) fn canvas_document(
    id: SpaceId,
    spec: CanvasSpec,
    frames: &[(String, String)],
    measure: MeasureBox<'_>,
    resolve: Resolve<'_>,
    now: Timestamp,
) -> Result<BuiltCanvas, AiNoteError> {
    validate_canvas_additions(&spec.nodes, &spec.shapes)?;
    let mut loaded = Loaded::new(Document::new(id, Layout::Canvas));
    let mut tx = Tx::new(&mut loaded.document, now);
    let additions = (spec.nodes, spec.shapes, spec.edges);
    let added = match apply_linked_additions(&mut tx, additions, measure, resolve, now) {
        Ok(added) => added,
        Err(err) => {
            tx.rollback();
            return Err(err);
        }
    };
    for (key, title) in frames {
        if let Some(&shape) = added.shape_map.get(key) {
            tx.set_shape_title(shape, title);
        }
    }
    apply_layers(&mut tx, &added.layers);
    let records = tx.finish();
    Ok((loaded, records, added))
}

/// `apply_canvas_additions`, with each `[[Title]]` in a node's text that
/// `resolve` names a link to that note.
fn apply_linked_additions(
    tx: &mut Tx<'_>,
    (nodes, shapes, edges): Additions,
    measure: MeasureBox<'_>,
    resolve: Resolve<'_>,
    now: Timestamp,
) -> Result<CanvasAdded, AiNoteError> {
    let mut node_map: HashMap<String, BoxId> = HashMap::new();
    let mut shape_map: HashMap<String, ShapeId> = HashMap::new();
    let mut created_nodes = Vec::with_capacity(nodes.len());
    let mut created_shapes = Vec::with_capacity(shapes.len());
    let mut layers: Vec<(Layered, CanvasLayer)> = vec![];
    let mut wanted_labels: Vec<(ShapeId, ShapeLabel, Option<CanvasLayer>)> = vec![];

    for node in nodes {
        let card = match &node.card {
            Some(card) => Some(card.new_card().ok_or_else(unresolved_card)?),
            None => None,
        };
        if let Some(crate::NewCard::Note { target, .. }) = &card
            && *target == tx.document().space()
        {
            return Err(AiNoteError::InvalidOp(
                "a note card can't show its own note".into(),
            ));
        }
        let box_id = match (node.image, card) {
            (_, Some(card)) => {
                // A note card without a height keeps room for a title and
                // a few lines; a link card fits its two.
                let least = match (&card, node.height) {
                    (crate::NewCard::Note { .. }, None) => Some(NOTE_CARD_SIZE[1]),
                    _ => None,
                };
                let id = tx.add_card_box([node.x, node.y], node.width, least, card.copied(now));
                if node.border.is_some() {
                    tx.set_border(id, node.border);
                }
                id
            }
            (Some(image), None) => {
                let id = tx.add_image_box([node.x, node.y], image, node.width);
                if let Some(ix) = tx.document().box_blocks(id).map(|run| run.start) {
                    tx.set_alt(ix, &node.alt);
                }
                if node.border.is_some() {
                    tx.set_border(id, node.border);
                }
                id
            }
            (None, None) => {
                let copies = linked_canvas_copies(&node.markdown, resolve, now);
                tx.add_box_with_width([node.x, node.y], node.width, node.border, copies)
            }
        };
        if node.fill.is_some() {
            tx.set_box_fill(box_id, node.fill);
        }
        if let Some(h) = node.height {
            let read = shown_height(tx.document(), box_id, measure);
            if let Some(least) = least_height(tx.document(), box_id, Some(h), read, measure) {
                let width = tx
                    .document()
                    .textbox(box_id)
                    .map_or(node.width, TextBox::width);
                tx.resize_box(box_id, width, Some(least));
            }
        }
        if let Some(ref key) = node.key {
            node_map.insert(key.clone(), box_id);
        }
        node_map.insert(box_id.to_string(), box_id);
        node_map.insert(box_id.to_string().replace('-', ""), box_id);
        if let Some(layer) = node.layer {
            layers.push((Layered::Box(box_id), layer));
        }
        created_nodes.push((node.key, box_id));
    }

    for shape in shapes {
        let shape_id = tx.add_shape(
            shape.kind,
            InkAnchor::Canvas { origin: [0., 0.] },
            [shape.x, shape.y],
            [shape.width, shape.height],
            shape.angle,
            shape.look,
        );
        if shape.kind.is_frame() && !shape.title.trim().is_empty() {
            tx.set_shape_title(shape_id, &shape.title);
        }
        if let Some(ref key) = shape.key {
            shape_map.insert(key.clone(), shape_id);
        }
        shape_map.insert(shape_id.to_string(), shape_id);
        shape_map.insert(shape_id.to_string().replace('-', ""), shape_id);
        if let Some(layer) = shape.layer {
            layers.push((Layered::Drawn(Held::Shape(shape_id)), layer));
        }
        if let Some(label) = shape
            .label
            .filter(|label| !label.markdown.trim().is_empty())
        {
            wanted_labels.push((shape_id, label, shape.layer));
        }
        created_shapes.push((shape.key, shape_id));
    }

    let mut created_edges = Vec::with_capacity(edges.len());
    for edge in edges {
        let from_at = resolve_edge_end(tx.document(), &edge.from, &node_map, &shape_map)?;
        let to_at = resolve_edge_end(tx.document(), &edge.to, &node_map, &shape_map)?;
        let from = End {
            at: from_at,
            head: edge.from_head,
        };
        let to = End {
            at: to_at,
            head: edge.to_head,
        };
        let Some(conn_id) = tx.add_line(
            InkAnchor::Canvas { origin: [0., 0.] },
            (from, to),
            edge.line,
            edge.look,
        ) else {
            return Err(AiNoteError::InvalidOp(
                "edge cannot connect a box or shape to itself".into(),
            ));
        };
        if !edge.label.is_empty() {
            tx.change_connection(conn_id, &ConnectionChange::Label(edge.label));
        }
        if let Some(layer) = edge.layer {
            layers.push((Layered::Drawn(Held::Line(conn_id)), layer));
        }
        created_edges.push((edge.key, conn_id));
    }

    let mut labels = Vec::with_capacity(wanted_labels.len());
    for (shape, label, layer) in wanted_labels {
        let copies = canvas_markdown_to_copies(&label.markdown, now);
        let Some(id) = place_label(tx, shape, None, Some(copies), label.at, measure, true) else {
            continue;
        };
        // A label goes where its shape goes, and stays just above it.
        if let Some(layer) = layer {
            layers.push((Layered::Box(id), layer));
        }
        labels.push((shape, id));
    }

    let stack: Vec<Layered> = created_shapes
        .iter()
        .map(|(_, id)| Layered::Drawn(Held::Shape(*id)))
        .chain(
            created_edges
                .iter()
                .map(|(_, id)| Layered::Drawn(Held::Line(*id))),
        )
        .chain(created_nodes.iter().map(|(_, id)| Layered::Box(*id)))
        .chain(labels.iter().map(|(_, id)| Layered::Box(*id)))
        .collect();
    tx.put_on_top(&stack);

    Ok(CanvasAdded {
        nodes: created_nodes,
        shapes: created_shapes,
        edges: created_edges,
        node_map,
        shape_map,
        layers,
        labels,
    })
}

/// A shape's box on the canvas, before it is turned: its top-left corner
/// and its size.
fn shape_rect(doc: &Document, shape: ShapeId) -> Option<([f32; 2], [f32; 2])> {
    let shape = doc.shape(shape)?;
    let origin = match shape.anchor() {
        InkAnchor::Canvas { origin } => origin,
        _ => [0., 0.],
    };
    let [x, y] = shape.at();
    Some(([origin[0] + x, origin[1] + y], shape.size()))
}

/// The text node that labels `shape`: the box grouped with it whose corner
/// lies inside it, the nearest its middle when there are several. A frame
/// has a title instead.
pub fn shape_label(doc: &Document, shape: ShapeId) -> Option<BoxId> {
    let group = doc
        .shape(shape)
        .filter(|shape| !shape.kind().is_frame())?
        .group()?;
    let ([l, t], [w, h]) = shape_rect(doc, shape)?;
    let middle = [l + w / 2., t + h / 2.];
    doc.boxes()
        .filter(|node| node.group() == Some(group))
        .filter(|node| {
            let [x, y] = node.origin();
            (l..=l + w).contains(&x) && (t..=t + h).contains(&y)
        })
        .min_by(|a, b| {
            let off = |node: &&TextBox| {
                let [x, y] = node.origin();
                (x + node.width() / 2. - middle[0]).hypot(y - middle[1])
            };
            off(a).total_cmp(&off(b))
        })
        .map(TextBox::id)
}

/// Every box that is a shape's label, found once for a whole note: a label
/// sits on its shape and paints plain.
pub fn shape_labels(doc: &Document) -> HashSet<BoxId> {
    doc.shapes()
        .filter(|shape| shape.group().is_some())
        .filter_map(|shape| shape_label(doc, shape.id()))
        .collect()
}

/// How far below the top inside edge a top label sits.
const LABEL_TOP: f32 = 12.;

/// The shape `label` labels, as `shape_label` finds a label: the shape in
/// its group whose label it is.
pub fn label_shape(doc: &Document, label: BoxId) -> Option<ShapeId> {
    let group = doc.textbox(label)?.group()?;
    doc.shapes()
        .filter(|shape| shape.group() == Some(group) && !shape.kind().is_frame())
        .find(|shape| shape_label(doc, shape.id()) == Some(label))
        .map(Shape::id)
}

/// How wide a label may run on a shape `width` wide: inside its edge on a
/// rectangle or a frame, and inside its narrower middle on an ellipse or a
/// diamond.
pub(crate) fn label_room(kind: ShapeKind, width: f32) -> f32 {
    let room = match kind {
        ShapeKind::Rectangle | ShapeKind::Frame => width - 2. * LABEL_TOP,
        ShapeKind::Ellipse => width * 0.7,
        ShapeKind::Diamond => width * 0.5,
    };
    room.clamp(TextBox::MIN_WIDTH, TextBox::MAX_WIDTH)
}

/// Where a label sits on its shape now: at the top when it is nearer the
/// top than the middle would put it.
fn label_at(doc: &Document, shape: ShapeId, label: BoxId, measure: MeasureBox<'_>) -> LabelAt {
    let (Some(([_, t], [_, h])), Some(node)) = (shape_rect(doc, shape), doc.textbox(label)) else {
        return LabelAt::Middle;
    };
    let [_, height] = measure(doc, label);
    let middle = (h - height) / 2.;
    match node.origin()[1] - t < middle - 4. {
        true => LabelAt::Top,
        false => LabelAt::Middle,
    }
}

/// How much room a shape grown to fit its label leaves around it, each way.
const LABEL_PAD: f32 = 6.;
/// The most a shape grows to, each way, to fit its label. A label too long
/// for that wraps, and the check reports it.
pub const GROW_MAX: f32 = 4000.;

/// The size a `kind` shape `size` big needs to hold a label box `label`
/// (its width and height) on as many rows as its text has, centred (or
/// along the top), with `LABEL_PAD` around it: `size`, grown each way that
/// is too small, up to `GROW_MAX`. A frame has a title, so it never grows.
pub fn size_to_hold(kind: ShapeKind, size: [f32; 2], label: [f32; 2], at: LabelAt) -> [f32; 2] {
    let [w, h] = size;
    let [lw, lh] = label;
    let [pw, ph] = [lw + 2. * LABEL_PAD, lh + 2. * LABEL_PAD];
    let grown = match kind {
        ShapeKind::Frame => return size,
        ShapeKind::Rectangle => {
            let tall = match at {
                LabelAt::Middle => ph,
                LabelAt::Top => LABEL_TOP + lh + LABEL_PAD,
            };
            [w.max(lw + 2. * LABEL_TOP), h.max(tall)]
        }
        // A label runs on 70% of an ellipse's width (`label_room`), and its
        // corners stay inside: (x / W)^2 + (y / H)^2 <= 1 for the padded box.
        ShapeKind::Ellipse => {
            let w = w.max(lw / 0.7).max(pw / 0.9);
            let across = pw / w;
            [w, h.max(ph / (1. - across * across).sqrt())]
        }
        // Half a diamond's width, and corners inside: x / W + y / H <= 1.
        ShapeKind::Diamond => {
            let w = w.max(lw / 0.5).max(pw / 0.8);
            [w, h.max(ph / (1. - pw / w))]
        }
    };
    [grown[0].min(GROW_MAX.max(w)), grown[1].min(GROW_MAX.max(h))]
}

/// Grows `shape` around its middle to hold its label `id` on as many rows
/// as the label's text has, as `size_to_hold` says. The label is measured
/// on one row as wide as a box may be first.
fn grow_to_label(tx: &mut Tx<'_>, shape: ShapeId, id: BoxId, at: LabelAt, measure: MeasureBox<'_>) {
    let Some(placed) = tx.document().shape(shape) else {
        return;
    };
    let (kind, anchor, [x, y], size, angle) = (
        placed.kind(),
        placed.anchor(),
        placed.at(),
        placed.size(),
        placed.angle(),
    );
    tx.fit_label_box(id, TextBox::MAX_WIDTH);
    let [wide, tall] = measure(tx.document(), id);
    // The label's box is its widest row and 2 wide; 2 more keeps it on its
    // rows once it is placed at the room the shape gives it.
    let need = size_to_hold(kind, size, [wide.ceil() + 4., tall.ceil()], at);
    if need[0] > size[0] + 0.5 || need[1] > size[1] + 0.5 {
        let need = [need[0].max(size[0]), need[1].max(size[1])];
        let at = [x - (need[0] - size[0]) / 2., y - (need[1] - size[1]) / 2.];
        tx.place_shape(shape, anchor, at, need, angle);
    }
}

/// Writes `copies` into `shape`'s label, a new text node grouped with the
/// shape when it has none, or keeps the label's text when `copies` is
/// `None`, then sizes it to its text and centres it across the shape, in
/// the middle or along the top. With `grow`, as the AI apps' tools place a
/// label, the shape first grows to fit it (`grow_to_label`). Gives back the
/// label's id.
fn place_label(
    tx: &mut Tx<'_>,
    shape: ShapeId,
    label: Option<BoxId>,
    copies: Option<Vec<Copied>>,
    at: LabelAt,
    measure: MeasureBox<'_>,
    grow: bool,
) -> Option<BoxId> {
    let kind = tx.document().shape(shape)?.kind();
    let ([l, t], [w, h]) = shape_rect(tx.document(), shape)?;
    let room = label_room(kind, w);
    let id = match label {
        Some(id) => {
            tx.resize_box(id, room, None);
            if let Some(copies) = copies {
                tx.replace_box_blocks(id, copies);
            }
            id
        }
        None => {
            let id = tx.add_box_with_width([l, t], room, None, copies.unwrap_or_default());
            let group = match tx.document().shape(shape)?.group() {
                Some(group) => group,
                None => {
                    let group = GroupId::generate();
                    tx.set_shape_group(shape, Some(group));
                    group
                }
            };
            tx.edit_box(id, |node| node.set_group(Some(group)));
            id
        }
    };
    let ([l, t], [w, h]) = match grow && !kind.is_frame() {
        true => {
            grow_to_label(tx, shape, id, at, measure);
            let rect = shape_rect(tx.document(), shape)?;
            tx.resize_box(id, label_room(kind, rect.1[0]), None);
            rect
        }
        false => ([l, t], [w, h]),
    };
    let room = label_room(kind, w);
    // Wrapped at the room it has, then no wider than its widest row, which
    // keeps every row as it wrapped, so the box centres with its text.
    let [wide, tall] = measure(tx.document(), id);
    tx.fit_label_box(id, (wide.ceil() + 2.).min(room));
    let top = match at {
        LabelAt::Middle => t + (h - tall) / 2.,
        LabelAt::Top if kind == ShapeKind::Rectangle => t + LABEL_TOP,
        LabelAt::Top => t + h * 0.2,
    };
    // A label bigger than a shape that didn't grow (one the user sized)
    // keeps its corner inside it, so it stays the shape's label.
    tx.move_box(id, [(l + (w - wide) / 2.).max(l), top.max(t)]);
    Some(id)
}

impl<P: Persist> Library<P> {
    /// Sizes the label `label` to its text again and centres it on its
    /// shape, where it sits now, in the middle or along the top, as the AI
    /// apps' tools place a label. The change joins the latest undo step, the
    /// typing that grew the label. False when `label` labels no shape or
    /// nothing moved.
    pub fn centre_label(
        &mut self,
        space: SpaceId,
        label: BoxId,
        measure: MeasureBox<'_>,
        now: Timestamp,
    ) -> bool {
        if !self.is_editable(space) {
            return false;
        }
        let Library {
            spaces,
            documents,
            tasks,
            sink,
            ..
        } = self;
        let Some(loaded) = documents.get_mut(&space) else {
            return false;
        };
        let Some(shape) = label_shape(&loaded.document, label) else {
            return false;
        };
        let at = label_at(&loaded.document, shape, label, measure);
        let mut tx = Tx::new(&mut loaded.document, now);
        place_label(&mut tx, shape, Some(label), None, at, measure, false);
        let records = tx.finish();
        if records.is_empty() {
            return false;
        }
        let mut batch = changes(&loaded.document, &records, tasks, now);
        notes::touched(spaces, &loaded.document, now, &mut batch);
        sink.persist(batch);
        loaded.history.join_latest(records);
        true
    }

    /// Sets box `id` to `width`, as wide as the text typed in it needs, so
    /// the box grows and shrinks with its text as it is written. Unlike a
    /// drag of its handle, it may go below `TextBox::MIN_WIDTH`. The change
    /// joins the latest undo step, the typing that changed the text. False
    /// when the box is not there or nothing changed.
    pub fn fit_box(&mut self, space: SpaceId, id: BoxId, width: f32, now: Timestamp) -> bool {
        self.size_box(space, id, width, now, false)
    }
    /// The default wrap column belongs to the insertion's undo record.
    pub fn start_fixed_box(
        &mut self,
        space: SpaceId,
        id: BoxId,
        width: f32,
        now: Timestamp,
    ) -> bool {
        self.size_box(space, id, width, now, true)
    }
    fn size_box(
        &mut self,
        space: SpaceId,
        id: BoxId,
        width: f32,
        now: Timestamp,
        fixed: bool,
    ) -> bool {
        if !self.is_editable(space) || !width.is_finite() {
            return false;
        }
        let Library {
            spaces,
            documents,
            tasks,
            sink,
            ..
        } = self;
        let Some(loaded) = documents.get_mut(&space) else {
            return false;
        };
        if loaded.document.textbox(id).is_none() {
            return false;
        }
        let mut tx = Tx::new(&mut loaded.document, now);
        if fixed {
            tx.text_width_mode(id, width, true);
        } else {
            tx.fit_label_box(id, width);
        }
        let records = tx.finish();
        if records.is_empty() {
            return false;
        }
        let mut batch = changes(&loaded.document, &records, tasks, now);
        notes::touched(spaces, &loaded.document, now, &mut batch);
        sink.persist(batch);
        loaded.history.join_latest(records);
        true
    }

    /// Names the notes Connect copies into AI apps, `ids`: what the user
    /// types or pastes into one lands as plain text. `true` when the set
    /// changed.
    pub fn set_plain_notes(&mut self, ids: std::collections::BTreeSet<SpaceId>) -> bool {
        let changed = self.plain_notes != ids;
        self.plain_notes = ids;
        changed
    }

    /// Ends a composition the IME didn't commit, from `start` to `end` of
    /// note `space`, as when the focus or the caret leaves it: its text
    /// stays as it stands, and in a note Connect copies into AI apps
    /// (`set_plain_notes`) it lands plain, as a commit does there, one
    /// undo step with the composition. Gives how many bytes went from it,
    /// `None` when nothing changed.
    pub fn end_composition(
        &mut self,
        space: SpaceId,
        start: crate::Point,
        end: crate::Point,
        now: Timestamp,
    ) -> Option<u32> {
        if !self.plain_notes.contains(&space) {
            return None;
        }
        let doc = self.shown(space)?;
        let range = doc.range(start, end)?;
        let text = doc.ime_text_in(range);
        crate::plain::first_unplain(&text)?;
        let gone = text.len() - crate::plain::plain_only(&text).len();
        let edit = crate::Edit::Insert {
            range,
            text,
            marks: doc.inherited_marks(range.start()),
            by: crate::InsertBy::CompositionEnd,
        };
        let at = Selected::Text(crate::Selection {
            anchor: start,
            head: end,
        });
        self.edit(space, at, edit, now)?;
        Some(gone as u32)
    }

    /// Takes every character that isn't plain text ([`crate::plain`]) but a
    /// private-use glyph the user had (`clean_spans`) out
    /// of note `space`'s text, its images' alt text, and the name it was
    /// given once, when it comes into the notes Connect copies into AI apps
    /// with some: a version of it first, so History has the old text, and
    /// no undo step, so Ctrl+Z never brings it back on its own. Returns how
    /// many it took out.
    pub fn clean_unplain(&mut self, space: SpaceId, now: Timestamp) -> usize {
        if !self.is_editable(space) {
            return 0;
        }
        let title = self
            .spaces
            .get(&space)
            .filter(|note| !note.auto_title())
            .and_then(|note| note.title())
            .map(|title| title.as_str().to_owned())
            .filter(|title| !crate::plain::clean_spans(title).is_empty());
        let alts: Vec<(usize, String, usize)> = match self.documents.get(&space) {
            Some(loaded) => loaded
                .document
                .iter()
                .enumerate()
                .filter_map(|(ix, (block, _))| {
                    let took = crate::plain::clean_spans(block.alt()).len();
                    (took > 0).then(|| (ix, crate::plain::clean_only(block.alt()), took))
                })
                .collect(),
            None => return 0,
        };
        let found: Vec<(usize, Vec<std::ops::Range<u32>>)> = match self.documents.get(&space) {
            Some(loaded) => loaded
                .document
                .iter()
                .enumerate()
                .filter_map(|(ix, (block, _))| {
                    let ranges: Vec<std::ops::Range<u32>> = crate::plain::clean_spans(block.text())
                        .into_iter()
                        .map(|span| span.start as u32..span.end as u32)
                        .collect();
                    (!ranges.is_empty()).then_some((ix, ranges))
                })
                .collect(),
            None => return 0,
        };
        if found.is_empty() && alts.is_empty() && title.is_none() {
            return 0;
        }
        self.sink.keep_version(space);
        let mut count = 0;
        if let Some(title) = title {
            let plain = crate::plain::clean_only(&title);
            count += title.chars().count() - plain.chars().count();
            self.rename_space(space, &plain, now);
        }
        let Library {
            spaces,
            documents,
            tasks,
            sink,
            ..
        } = self;
        let Some(loaded) = documents.get_mut(&space) else {
            return count;
        };
        let mut tx = Tx::new(&mut loaded.document, now);
        for (ix, ranges) in found {
            for range in ranges.into_iter().rev() {
                tx.remove_text(ix, range);
                count += 1;
            }
        }
        for (ix, alt, took) in alts {
            tx.set_alt(ix, &alt);
            count += took;
        }
        let records = tx.finish();
        if records.is_empty() {
            return count;
        }
        let mut batch = changes(&loaded.document, &records, tasks, now);
        notes::touched(spaces, &loaded.document, now, &mut batch);
        sink.persist(batch);
        count
    }

    /// Gives the box `id`, just started by typing, the look the text tool
    /// was set to before it existed: its text and frame, and a background
    /// and border when they are set. It joins the step that started the
    /// box, as `fit_box` does, so one undo removes the box with its look.
    pub fn style_new_box(
        &mut self,
        space: SpaceId,
        id: BoxId,
        (text, frame): (BoxText, crate::BoxFrame),
        fill: Option<BoxFill>,
        border: Option<Tint>,
        now: Timestamp,
    ) -> bool {
        if !self.is_editable(space) {
            return false;
        }
        let Library {
            spaces,
            documents,
            tasks,
            sink,
            ..
        } = self;
        let Some(loaded) = documents.get_mut(&space) else {
            return false;
        };
        if loaded.document.textbox(id).is_none() {
            return false;
        }
        let mut tx = Tx::new(&mut loaded.document, now);
        tx.edit_box(id, |textbox| {
            textbox.set_text(text);
            textbox.set_frame(frame);
        });
        if fill.is_some() {
            tx.set_box_fill(id, fill);
        }
        if border.is_some() {
            tx.set_border(id, border);
        }
        let records = tx.finish();
        if records.is_empty() {
            return false;
        }
        let mut batch = changes(&loaded.document, &records, tasks, now);
        notes::touched(spaces, &loaded.document, now, &mut batch);
        sink.persist(batch);
        loaded.history.join_latest(records);
        true
    }
}

/// Sends to the back, then brings to the front, what a call asked to move,
/// each keeping its order among the rest it moves with.
fn apply_layers(tx: &mut Tx<'_>, layers: &[(Layered, CanvasLayer)]) {
    for want in [CanvasLayer::Back, CanvasLayer::Front] {
        let picked: HashSet<Layered> = layers
            .iter()
            .filter(|(_, layer)| *layer == want)
            .map(|(held, _)| *held)
            .collect();
        if picked.is_empty() {
            continue;
        }
        let to = match want {
            CanvasLayer::Back => Reorder::ToBack,
            CanvasLayer::Front => Reorder::ToFront,
        };
        tx.restack(&picked, to);
    }
}

/// The edit distance between two short strings, such as two UUIDs.
fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut last = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let here = row[j + 1];
            row[j + 1] = (last + usize::from(ca != cb)).min(row[j] + 1).min(here + 1);
            last = here;
        }
    }
    row[b.len()]
}

/// The id among `ids` that `want` most likely meant to name: one a few
/// characters off, as a mistyped UUID is.
fn closest(want: &str, ids: impl Iterator<Item = String>) -> Option<String> {
    let want = want.trim().to_ascii_lowercase();
    ids.map(|id| (edit_distance(&want, &id), id))
        .filter(|(distance, _)| *distance <= 4)
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, id)| id)
}

/// The ids of what `doc` holds of one kind: `node`, `shape`, or `edge`.
fn ids_of(kind: &str, doc: &Document) -> Vec<String> {
    match kind {
        "node" => doc.boxes().map(|b| b.id().to_string()).collect(),
        "shape" => doc.shapes().map(|s| s.id().to_string()).collect(),
        _ => doc.connections().map(|c| c.id().to_string()).collect(),
    }
}

/// The error for a `kind` (`node`, `shape`, or `edge`) id the note doesn't
/// hold, naming the one it most likely meant.
fn missing(kind: &str, id: &str, doc: &Document) -> AiNoteError {
    let hint = match closest(id, ids_of(kind, doc).into_iter()) {
        Some(near) => format!("; did you mean {near}?"),
        None => format!("; read the note for its {kind} ids"),
    };
    AiNoteError::InvalidOp(format!("{kind} {id} not found{hint}"))
}

fn resolve_edge_end(
    doc: &Document,
    end: &CanvasEdgeEndSpec,
    node_map: &HashMap<String, BoxId>,
    shape_map: &HashMap<String, ShapeId>,
) -> Result<EndAt, AiNoteError> {
    match end {
        CanvasEdgeEndSpec::Free { at } => {
            if !within_reach(at) {
                return Err(AiNoteError::InvalidOp(
                    "edge free point out of range".into(),
                ));
            }
            Ok(EndAt::Free { at: *at })
        }
        CanvasEdgeEndSpec::Target {
            id,
            side,
            prefer_shape,
        } => {
            let try_shape = || -> Option<EndAt> {
                if let Some(&sid) = shape_map.get(id) {
                    return Some(EndAt::Shape {
                        shape: sid,
                        side: *side,
                    });
                }
                let parsed = ShapeId::parse_str(id)?;
                doc.shape(parsed).map(|_| EndAt::Shape {
                    shape: parsed,
                    side: *side,
                })
            };
            let try_box = || -> Option<EndAt> {
                if let Some(&bid) = node_map.get(id) {
                    return Some(EndAt::Box {
                        textbox: bid,
                        side: *side,
                    });
                }
                let parsed = BoxId::parse_str(id)?;
                doc.textbox(parsed).map(|_| EndAt::Box {
                    textbox: parsed,
                    side: *side,
                })
            };
            let resolved = if *prefer_shape {
                try_shape().or_else(try_box)
            } else {
                try_box().or_else(try_shape)
            };
            resolved.ok_or_else(|| {
                let looks_like_id = BoxId::parse_str(id).is_some();
                let hint = if looks_like_id {
                    let ids = ids_of("node", doc).into_iter().chain(ids_of("shape", doc));
                    match closest(id, ids) {
                        Some(near) => format!("no node or shape in this note has that id; did you mean {near}?"),
                        None => "no node or shape in this note has that id; read the note for them".into(),
                    }
                } else {
                    "a symbolic key only names a node or shape added in the same call; use its id from the reply that made it, or from a read".into()
                };
                AiNoteError::InvalidOp(format!("edge target {id:?} not found: {hint}"))
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::Edit;
    use crate::export::json_canvas;
    use crate::ink::{InkColor, InkWidth};
    use crate::library::Snapshot;
    use crate::shape::{Dash, Fill, Rough};

    /// A rough measure for a label: about 7 units a character, 22 a row.
    fn rough(doc: &Document, id: BoxId) -> [f32; 2] {
        let text: String = doc
            .box_blocks(id)
            .map(|run| {
                run.filter_map(|ix| Some(doc.get(ix)?.text().to_owned()))
                    .collect()
            })
            .unwrap_or_default();
        [text.chars().count() as f32 * 7., 22.]
    }

    fn fresh_lib() -> Library<Vec<Vec<Change>>> {
        Library::open(Snapshot::default(), vec![], Timestamp::from_millis(1000))
    }

    #[test]
    fn allowlist_hides_untagged_notes_and_revokes_immediately_when_untagged() {
        let now = Timestamp::from_millis(2000);
        let mut lib = fresh_lib();

        // Create a private note (no #ai tag).
        let private_id = lib.create_space(Layout::Pages, now);
        lib.rename_space(private_id, "Private Diary", now);

        // Private note is completely invisible to AI APIs.
        assert!(!lib.is_ai_note(private_id, "ai"));
        assert!(lib.ai_notes("ai").is_empty());
        assert_eq!(
            lib.apply_ai_page_ops(
                private_id,
                "ai",
                None,
                vec![PageOp::AppendMarkdown {
                    markdown: "peek".into(),
                }],
                now,
            ),
            Err(AiNoteError::NotFound)
        );
        // Missing UUID produces the exact same NotFound error.
        let bogus = SpaceId::from_bytes(&[0x55; 16]).unwrap();
        assert_eq!(
            lib.apply_ai_page_ops(bogus, "ai", None, vec![], now),
            Err(AiNoteError::NotFound)
        );

        // AI-created note is automatically tagged #ai and does not hijack UI.
        let (ai_id, block_ids) = lib
            .create_ai_page(
                Some("AI Spec"),
                parse_markdown("# Overview\n\n- Item 1"),
                "ai",
                &[],
                now,
            )
            .unwrap();
        assert_eq!(lib.ui().open_space(), Some(private_id));
        assert!(lib.is_ai_note(ai_id, "ai"));
        assert_eq!(lib.ai_notes("ai").len(), 1);
        assert_eq!(block_ids.len(), 2);

        // Removing #ai immediately revokes access.
        let ai_tag = lib.ai_tag_id("ai").unwrap();
        lib.untag_space(ai_id, ai_tag).unwrap();
        assert!(!lib.is_ai_note(ai_id, "ai"));
        assert_eq!(
            lib.apply_ai_page_ops(ai_id, "ai", None, vec![], now),
            Err(AiNoteError::NotFound)
        );
    }

    #[test]
    fn a_trashed_ai_note_leaves_ai_access_until_it_is_restored() {
        let now = Timestamp::from_millis(2000);
        let mut lib = fresh_lib();
        let (kept, _) = lib
            .create_ai_page(Some("Kept"), parse_markdown("Stays"), "ai", &[], now)
            .unwrap();
        let (gone, _) = lib
            .create_ai_page(Some("Gone"), parse_markdown("Goes"), "ai", &[], now)
            .unwrap();
        lib.trash_space(gone, Timestamp::from_millis(2500));
        assert!(!lib.is_ai_note(gone, "ai"));
        // It is still found in the Trash, with when it went there.
        let (note, at) = lib.trashed_ai_note(gone, "ai").unwrap();
        assert_eq!((note.id(), at), (gone, Timestamp::from_millis(2500)));
        assert!(lib.trashed_ai_note(kept, "ai").is_none());
        let in_trash: Vec<SpaceId> = lib
            .trashed_ai_notes("ai")
            .iter()
            .map(|(s, _)| s.id())
            .collect();
        assert_eq!(in_trash, [gone]);
        assert!(lib.trashed_ai_notes("other").is_empty());
        let listed: Vec<SpaceId> = lib.ai_notes("ai").iter().map(|s| s.id()).collect();
        assert_eq!(listed, [kept]);
        assert_eq!(
            lib.apply_ai_page_ops(gone, "ai", None, vec![], now),
            Err(AiNoteError::NotFound)
        );
        // Restored from the Trash, it is an AI note again, tag and all.
        lib.restore_space(gone, now);
        assert!(lib.is_ai_note(gone, "ai"));
        assert!(lib.trashed_ai_notes("ai").is_empty());
        assert_eq!(lib.ai_notes("ai").len(), 2);
        // The Inbox is never an AI note, so it can't be trashed this way.
        assert!(!lib.is_ai_note(SpaceId::INBOX, "ai"));
    }

    #[test]
    fn targeted_page_edits_preserve_ink_anchors_and_support_single_step_undo() {
        let now = Timestamp::from_millis(3000);
        let mut lib = fresh_lib();
        let (space, blocks) = lib
            .create_ai_page(
                Some("Ink Page"),
                parse_markdown("Hello world\n\nSecond paragraph"),
                "ai",
                &[],
                now,
            )
            .unwrap();
        let first_block = blocks[0];
        let second_block = blocks[1];

        // Anchor a pen stroke onto "world" (byte offset 6) in block 0.
        lib.edit(
            space,
            Selected::Nothing,
            Edit::AddStroke {
                anchor: InkAnchor::Text {
                    block: first_block,
                    at: 6,
                },
                width: InkWidth::Medium,
                color: InkColor::Red,
                points: vec![[0., 0.], [10., 4.]],
            },
            now,
        )
        .unwrap();

        // Targeted replace: "Hello" -> "Greetings" shifts offset 6 -> 10, preserving block ID & stroke.
        lib.apply_ai_page_ops(
            space,
            "ai",
            None,
            vec![
                PageOp::ReplaceText {
                    block_id: Some(first_block),
                    find: "Hello".into(),
                    replace: "Greetings".into(),
                    all: false,
                },
                PageOp::AppendMarkdown {
                    markdown: "- Added bullet".into(),
                },
            ],
            now,
        )
        .unwrap();

        let doc = lib.document(space).unwrap();
        assert_eq!(doc.block(first_block).unwrap().text(), "Greetings world");
        assert_eq!(doc.block(second_block).unwrap().text(), "Second paragraph");
        let stroke = doc.strokes().next().unwrap();
        assert_eq!(
            stroke.anchor(),
            InkAnchor::Text {
                block: first_block,
                at: 10
            }
        );

        // Single Ctrl+Z undoes both operations and restores the original ink anchor!
        lib.undo(space, now).unwrap();
        let doc = lib.document(space).unwrap();
        assert_eq!(doc.block(first_block).unwrap().text(), "Hello world");
        assert_eq!(doc.iter().count(), 2);
        let stroke = doc.strokes().next().unwrap();
        assert_eq!(
            stroke.anchor(),
            InkAnchor::Text {
                block: first_block,
                at: 6
            }
        );
    }

    #[test]
    fn done_ticks_only_checklist_items() {
        let now = Timestamp::from_millis(3000);
        let mut lib = fresh_lib();
        let (space, blocks) = lib
            .create_ai_page(
                None,
                parse_markdown("## Plan\n\nA paragraph\n\n- [ ] Task"),
                "ai",
                &[],
                now,
            )
            .unwrap();
        let [heading, para, task] = [blocks[0], blocks[1], blocks[2]];
        let done = |block_id, kind| PageOp::UpdateBlock {
            block_id,
            kind,
            markdown: None,
            done: Some(true),
            lang: None,
        };

        let err = lib
            .apply_ai_page_ops(
                space,
                "ai",
                None,
                vec![done(task, None), done(heading, None)],
                now,
            )
            .unwrap_err();
        // The second op is refused, and the error says which.
        let AiNoteError::InOp {
            index: 1,
            message: msg,
        } = err
        else {
            panic!("{err:?}");
        };
        assert!(msg.contains("is a heading2, not a checklist item"), "{msg}");
        let doc = lib.document(space).unwrap();
        assert_eq!(
            doc.block(heading).unwrap().kind(),
            BlockKind::Heading(HeadingLevel::Two)
        );
        assert_eq!(
            doc.block(task).unwrap().kind(),
            BlockKind::Check { done: false }
        );

        let err = lib
            .apply_ai_page_ops(
                space,
                "ai",
                None,
                vec![done(para, Some(BlockKind::Bulleted))],
                now,
            )
            .unwrap_err();
        assert!(format!("{err:?}").contains("done only applies to checklist items"));

        lib.apply_ai_page_ops(
            space,
            "ai",
            None,
            vec![
                done(task, None),
                done(para, Some(BlockKind::Check { done: false })),
            ],
            now,
        )
        .unwrap();
        let doc = lib.document(space).unwrap();
        assert_eq!(
            doc.block(task).unwrap().kind(),
            BlockKind::Check { done: true }
        );
        assert_eq!(
            doc.block(para).unwrap().kind(),
            BlockKind::Check { done: true }
        );
        assert_eq!(doc.block(para).unwrap().text(), "A paragraph");
    }

    #[test]
    fn page_edits_say_what_was_added_updated_and_removed() {
        let now = Timestamp::from_millis(3000);
        let mut lib = fresh_lib();
        let (space, blocks) = lib
            .create_ai_page(
                None,
                parse_markdown("## Plan\n\nKeep\n\nChange\n\nDrop"),
                "ai",
                &[],
                now,
            )
            .unwrap();
        let [keep, change, drop] = [blocks[1], blocks[2], blocks[3]];
        let update = |block_id, text: &str| PageOp::UpdateBlock {
            block_id,
            kind: None,
            markdown: Some(text.into()),
            done: None,
            lang: None,
        };
        let edits = lib
            .apply_ai_page_ops(
                space,
                "ai",
                None,
                vec![
                    PageOp::InsertAfter {
                        block_id: keep,
                        markdown: "New one\n\nNew two".into(),
                    },
                    update(change, "Changed"),
                    replace(Some(change), "Changed", "Twice", false),
                    PageOp::RemoveBlock { block_id: drop },
                    PageOp::AppendMarkdown {
                        markdown: "Last".into(),
                    },
                ],
                now,
            )
            .unwrap();
        let doc = lib.document(space).unwrap();
        let texts: Vec<&str> = edits
            .added
            .iter()
            .map(|id| doc.block(*id).unwrap().text())
            .collect();
        assert_eq!(texts, vec!["New one", "New two", "Last"]);
        // Changed twice, listed once.
        assert_eq!(edits.updated, vec![change]);
        assert_eq!(edits.removed, vec![(drop, BlockKind::Paragraph)]);

        // Changed and then removed in one call: only removed.
        let edits = lib
            .apply_ai_page_ops(
                space,
                "ai",
                None,
                vec![
                    update(change, "Edited"),
                    PageOp::RemoveBlock { block_id: change },
                ],
                now,
            )
            .unwrap();
        assert!(edits.added.is_empty() && edits.updated.is_empty());
        assert_eq!(edits.removed, vec![(change, BlockKind::Paragraph)]);

        // Emptying the page leaves an empty paragraph, listed as added.
        let ids: Vec<BlockId> = lib
            .document(space)
            .unwrap()
            .iter()
            .map(|(block, _)| block.id())
            .collect();
        let edits = lib
            .apply_ai_page_ops(
                space,
                "ai",
                None,
                ids.iter()
                    .map(|id| PageOp::RemoveBlock { block_id: *id })
                    .collect(),
                now,
            )
            .unwrap();
        let doc = lib.document(space).unwrap();
        assert_eq!(edits.removed.len(), ids.len());
        assert_eq!(edits.added.len(), 1);
        let kept = doc.block(edits.added[0]).unwrap();
        assert_eq!((kept.kind(), kept.text()), (BlockKind::Paragraph, ""));
        assert_eq!(doc.iter().len(), 1);
    }

    #[test]
    fn a_block_is_found_by_text_in_exactly_one_block() {
        let now = Timestamp::from_millis(3000);
        let mut lib = fresh_lib();
        let (space, blocks) = lib
            .create_ai_page(
                None,
                parse_markdown("## Risks\n\nThe **launch** date\n\nA risk\n\nAnother risk"),
                "ai",
                &[],
                now,
            )
            .unwrap();
        assert_eq!(lib.find_ai_block(space, "ai", "Risks"), Ok(blocks[0]));
        assert_eq!(lib.find_ai_block(space, "ai", "launch date"), Ok(blocks[1]));
        let err = format!("{:?}", lib.find_ai_block(space, "ai", "risk").unwrap_err());
        assert!(err.contains("is in 2 blocks"), "{err}");
        assert!(err.contains(&blocks[2].to_string()), "{err}");
        let err = format!(
            "{:?}",
            lib.find_ai_block(space, "ai", "**launch**").unwrap_err()
        );
        assert!(err.contains("no block in this note has the text"), "{err}");
        assert!(lib.find_ai_block(space, "ai", "").is_err());
    }

    #[test]
    fn replace_text_across_marks_keeps_the_shared_ends_and_reports_the_rest() {
        let now = Timestamp::from_millis(3000);
        let mut lib = fresh_lib();
        let (space, blocks) = lib
            .create_ai_page(
                None,
                parse_markdown("Our **flagship** platform\n\nA **bold** and *slanted* end"),
                "ai",
                &[],
                now,
            )
            .unwrap();
        let [ours, mixed] = [blocks[0], blocks[1]];
        let edits = lib
            .apply_ai_page_ops(
                space,
                "ai",
                None,
                vec![replace(
                    Some(ours),
                    "flagship platform",
                    "headline platform",
                    false,
                )],
                now,
            )
            .unwrap();
        let doc = lib.document(space).unwrap();
        let block = doc.block(ours).unwrap();
        assert_eq!(block.text(), "Our headline platform");
        assert!(block.marks().covers(4..12, crate::Mark::Bold));
        assert!(!block.marks().covers(12..13, crate::Mark::Bold));
        assert!(edits.mixed_marks.is_empty());

        // The changed part itself spans bold and plain: reported.
        let edits = lib
            .apply_ai_page_ops(
                space,
                "ai",
                None,
                vec![replace(Some(mixed), "bold and", "big or", false)],
                now,
            )
            .unwrap();
        assert_eq!(edits.mixed_marks, vec![mixed]);
        assert_eq!(
            lib.document(space).unwrap().block(mixed).unwrap().text(),
            "A big or slanted end"
        );
        assert_eq!(shared_ends("aa", "a"), (1, 0));
        assert_eq!(shared_ends("é x", "é y"), (3, 0));
    }

    fn replace(block_id: Option<BlockId>, find: &str, with: &str, all: bool) -> PageOp {
        PageOp::ReplaceText {
            block_id,
            find: find.into(),
            replace: with.into(),
            all,
        }
    }

    #[test]
    fn replace_text_keeps_marks_and_matches_once_unless_all() {
        let now = Timestamp::from_millis(3000);
        let mut lib = fresh_lib();
        let (space, blocks) = lib
            .create_ai_page(
                None,
                parse_markdown("Ship **fast** now\n\na b a b a\n\nonly here: atlas"),
                "ai",
                &[],
                now,
            )
            .unwrap();
        let [bold, repeats, _] = [blocks[0], blocks[1], blocks[2]];

        // The bold word stays bold.
        lib.apply_ai_page_ops(
            space,
            "ai",
            None,
            vec![replace(Some(bold), "fast", "quick", false)],
            now,
        )
        .unwrap();
        let doc = lib.document(space).unwrap();
        let block = doc.block(bold).unwrap();
        assert_eq!(block.text(), "Ship quick now");
        assert!(block.marks().covers(5..10, crate::Mark::Bold));
        assert!(!block.marks().covers(4..5, crate::Mark::Bold));

        // Several matches need all.
        let err = lib
            .apply_ai_page_ops(
                space,
                "ai",
                None,
                vec![replace(Some(repeats), "a", "x", false)],
                now,
            )
            .unwrap_err();
        assert!(format!("{err:?}").contains("3 times"), "{err:?}");
        let edits = lib
            .apply_ai_page_ops(
                space,
                "ai",
                None,
                vec![replace(Some(repeats), "a", "x", true)],
                now,
            )
            .unwrap();
        assert_eq!(edits.replaced, 3);
        assert_eq!(edits.updated, vec![repeats]);
        assert!(edits.added.is_empty() && edits.removed.is_empty());
        assert_eq!(
            lib.document(space).unwrap().block(repeats).unwrap().text(),
            "x b x b x"
        );

        // Without a block_id the whole note is searched.
        let edits = lib
            .apply_ai_page_ops(
                space,
                "ai",
                None,
                vec![replace(None, "atlas", "Atlas", false)],
                now,
            )
            .unwrap();
        assert_eq!(edits.replaced, 1);
        let err = lib
            .apply_ai_page_ops(space, "ai", None, vec![replace(None, "b", "B", false)], now)
            .unwrap_err();
        let AiNoteError::InOp {
            index: 0,
            message: msg,
        } = err
        else {
            panic!("{err:?}")
        };
        assert!(
            msg.contains("is in this note 2 times") && msg.contains(&repeats.to_string()),
            "{msg}"
        );
        let err = lib
            .apply_ai_page_ops(
                space,
                "ai",
                None,
                vec![replace(None, "zebra", "z", false)],
                now,
            )
            .unwrap_err();
        assert!(format!("{err:?}").contains("isn't in this note"));
    }

    #[test]
    fn update_block_changes_one_block_and_takes_raw_code() {
        let now = Timestamp::from_millis(3000);
        let mut lib = fresh_lib();
        let (space, blocks) = lib
            .create_ai_page(
                None,
                parse_markdown("Para\n\n```\nold\n```"),
                "ai",
                &[],
                now,
            )
            .unwrap();
        let [para, code] = [blocks[0], blocks[1]];
        let update = |block_id, markdown: &str, lang| PageOp::UpdateBlock {
            block_id,
            kind: None,
            markdown: Some(markdown.into()),
            done: None,
            lang,
        };

        let err = lib
            .apply_ai_page_ops(
                space,
                "ai",
                None,
                vec![update(para, "One\n\n- two", None)],
                now,
            )
            .unwrap_err();
        assert!(
            format!("{err:?}").contains("change takes one block"),
            "{err:?}"
        );
        lib.apply_ai_page_ops(space, "ai", None, vec![update(para, "## Title", None)], now)
            .unwrap();
        let doc = lib.document(space).unwrap();
        assert_eq!(
            doc.block(para).unwrap().kind(),
            BlockKind::Heading(HeadingLevel::Two)
        );
        assert_eq!(doc.block(para).unwrap().text(), "Title");

        lib.apply_ai_page_ops(
            space,
            "ai",
            None,
            vec![update(
                code,
                "```python\nx = 1\n```",
                Some(CodeLang::Python),
            )],
            now,
        )
        .unwrap();
        let doc = lib.document(space).unwrap();
        assert_eq!(doc.block(code).unwrap().text(), "x = 1");
        assert_eq!(
            doc.block(code).unwrap().kind(),
            BlockKind::Code(CodeLang::Python)
        );

        let err = lib
            .apply_ai_page_ops(
                space,
                "ai",
                None,
                vec![update(para, "x", Some(CodeLang::Rust))],
                now,
            )
            .unwrap_err();
        assert!(
            format!("{err:?}").contains("lang only applies to code blocks"),
            "{err:?}"
        );
        assert_eq!(raw_code("~~~~\n```\ninner\n```\n~~~~"), "```\ninner\n```");
        assert_eq!(raw_code("plain\ncode"), "plain\ncode");
    }

    #[test]
    fn canvas_reverse_import_creates_shapes_and_shape_attached_arrows_and_exports_them() {
        let now = Timestamp::from_millis(4000);
        let mut lib = fresh_lib();
        let spec = CanvasSpec {
            nodes: vec![CanvasNodeSpec {
                height: None,
                fill: None,
                key: Some("n1".into()),
                x: 0.0,
                y: 0.0,
                width: 280.0,
                border: Some(Tint::Tag(crate::TagColor::Blue)),
                markdown: "# Start\n\n- Step **one**".into(),
                layer: None,
                image: None,
                alt: String::new(),
                card: None,
            }],
            shapes: vec![CanvasShapeSpec {
                title: String::new(),
                key: Some("s1".into()),
                kind: ShapeKind::Diamond,
                x: 400.0,
                y: 20.0,
                width: 140.0,
                height: 100.0,
                angle: 0.0,
                look: Look {
                    stroke: InkColor::Blue,
                    fill: Fill::Hatch,
                    fill_color: InkColor::Blue,
                    width: InkWidth::Medium,
                    dash: Dash::Dashed,
                    rough: Rough::Some,
                    round: false,
                    opacity: 90,
                    gradient: None,
                },
                layer: None,
                label: None,
            }],
            edges: vec![CanvasEdgeSpec {
                key: Some("e1".into()),
                from: CanvasEdgeEndSpec::Target {
                    id: "n1".into(),
                    side: BoxSide::Right,
                    prefer_shape: false,
                },
                from_head: Head::None,
                to: CanvasEdgeEndSpec::Target {
                    id: "s1".into(),
                    side: BoxSide::Left,
                    prefer_shape: true,
                },
                to_head: Head::Arrow,
                label: "decides".into(),
                line: LineStyle::Elbow,
                look: Look::plain_line(InkColor::Tint(Tint::Tag(crate::TagColor::Green))),
                layer: None,
            }],
        };

        let created = lib
            .create_ai_canvas(Some("Flow"), spec, "ai", &[], &rough, now)
            .unwrap();
        assert!(lib.is_ai_note(created.space_id, "ai"));
        assert_eq!(created.node_ids.len(), 1);
        assert_eq!(created.shape_ids.len(), 1);
        assert_eq!(created.edge_ids.len(), 1);

        let doc = lib.document(created.space_id).unwrap();
        let (exported, _) = json_canvas(doc, "Flow", |_| "png");
        assert!(exported.contains("\"shapes\":"));
        assert!(exported.contains("\"kind\":\"diamond\""));
        assert!(exported.contains("\"fromNode\":"));
        assert!(exported.contains("\"toShape\":"));
        assert!(exported.contains("\"label\":\"decides\""));
        assert!(exported.contains("\"lineStyle\":\"elbow\""));

        // Add ink anchored inside node n1, then delete node n1 via AI: ink survives pinned to canvas!
        let box_id = created.node_ids[0].1;
        let first_block = doc
            .box_blocks(box_id)
            .unwrap()
            .next()
            .and_then(|ix| doc.get(ix))
            .unwrap()
            .id();
        lib.edit(
            created.space_id,
            Selected::Nothing,
            Edit::AddStroke {
                anchor: InkAnchor::Text {
                    block: first_block,
                    at: 0,
                },
                width: InkWidth::Fine,
                color: InkColor::Ink,
                points: vec![[1., 1.], [5., 5.]],
            },
            now,
        )
        .unwrap();

        lib.apply_ai_canvas_ops(
            created.space_id,
            "ai",
            None,
            CanvasOps {
                remove_nodes: vec![box_id],
                ..CanvasOps::default()
            },
            &rough,
            now,
        )
        .unwrap();

        let doc = lib.document(created.space_id).unwrap();
        assert_eq!(doc.boxes().len(), 0);
        assert_eq!(doc.strokes().len(), 1);
        assert!(matches!(
            doc.strokes().next().unwrap().anchor(),
            InkAnchor::Canvas { .. }
        ));
    }

    #[test]
    fn mid_transaction_errors_roll_back_cleanly_without_partial_state_or_ghost_spaces() {
        let now = Timestamp::from_millis(5000);
        let mut lib = fresh_lib();

        // 1. Failing create_ai_canvas (missing edge target) leaves zero ghost spaces.
        let bad_canvas = CanvasSpec {
            nodes: vec![CanvasNodeSpec {
                height: None,
                fill: None,
                key: Some("a".into()),
                x: 0.0,
                y: 0.0,
                width: 240.0,
                border: None,
                markdown: "hi".into(),
                layer: None,
                image: None,
                alt: String::new(),
                card: None,
            }],
            shapes: vec![],
            edges: vec![CanvasEdgeSpec {
                key: None,
                from: CanvasEdgeEndSpec::Target {
                    id: "a".into(),
                    side: BoxSide::Right,
                    prefer_shape: false,
                },
                from_head: Head::None,
                to: CanvasEdgeEndSpec::Target {
                    id: "missing".into(),
                    side: BoxSide::Left,
                    prefer_shape: false,
                },
                to_head: Head::Arrow,
                label: String::new(),
                line: LineStyle::Curve,
                look: Look::default(),
                layer: None,
            }],
        };
        assert!(
            lib.create_ai_canvas(Some("Bad"), bad_canvas, "ai", &[], &rough, now)
                .is_err()
        );
        assert!(
            lib.active().next().is_none(),
            "no ghost space left in library"
        );

        // 2. Failing apply_ai_page_ops rolls back earlier ops in the same batch and skips rename.
        let (page, blocks) = lib
            .create_ai_page(Some("Original"), parse_markdown("Keep me"), "ai", &[], now)
            .unwrap();
        let err = lib.apply_ai_page_ops(
            page,
            "ai",
            Some("Should Not Rename"),
            vec![
                PageOp::AppendMarkdown {
                    markdown: "Temporary line".into(),
                },
                PageOp::ReplaceText {
                    block_id: Some(blocks[0]),
                    find: "not present".into(),
                    replace: "x".into(),
                    all: false,
                },
            ],
            now,
        );
        assert!(err.is_err());
        assert_eq!(
            lib.space(page).unwrap().title().unwrap().as_str(),
            "Original"
        );
        assert_eq!(lib.document(page).unwrap().iter().count(), 1);
        assert_eq!(
            lib.document(page).unwrap().block(blocks[0]).unwrap().text(),
            "Keep me"
        );
    }

    #[test]
    fn flashcards_on_a_space_go_beside_its_shapes_too() {
        let now = Timestamp::from_millis(6000);
        let mut lib = fresh_lib();
        let created = lib
            .create_ai_canvas(
                Some("Flow"),
                CanvasSpec {
                    nodes: vec![],
                    shapes: vec![CanvasShapeSpec {
                        title: String::new(),
                        key: Some("s".into()),
                        kind: ShapeKind::Ellipse,
                        x: 500.0,
                        y: 20.0,
                        width: 200.0,
                        height: 80.0,
                        angle: 0.0,
                        look: Look::default(),
                        layer: None,
                        label: None,
                    }],
                    edges: vec![],
                },
                "ai",
                &[],
                &rough,
                now,
            )
            .unwrap();
        let added = lib
            .add_ai_flashcards(
                created.space_id,
                "ai",
                vec![("?? Q\nA".to_owned(), Marks::default())],
                now,
            )
            .unwrap();
        let (_, [x, y]) = added.node.unwrap();
        assert_eq!(
            [x, y],
            [748.0, 20.0],
            "48 right of the ellipse's right edge at 700"
        );
    }

    #[test]
    fn shape_look_patch_preserves_unspecified_style_fields() {
        let now = Timestamp::from_millis(6000);
        let mut lib = fresh_lib();
        let created = lib
            .create_ai_canvas(
                Some("Styled"),
                CanvasSpec {
                    nodes: vec![],
                    shapes: vec![CanvasShapeSpec {
                        title: String::new(),
                        key: Some("s".into()),
                        kind: ShapeKind::Rectangle,
                        x: 10.0,
                        y: 10.0,
                        width: 100.0,
                        height: 80.0,
                        angle: 0.0,
                        look: Look {
                            stroke: InkColor::Red,
                            fill: Fill::Hatch,
                            fill_color: InkColor::Blue,
                            width: InkWidth::Bold,
                            dash: Dash::Dashed,
                            rough: Rough::Full,
                            round: true,
                            opacity: 80,
                            gradient: None,
                        },
                        layer: None,
                        label: None,
                    }],
                    edges: vec![],
                },
                "ai",
                &[],
                &rough,
                now,
            )
            .unwrap();
        let sid = created.shape_ids[0].1;
        lib.apply_ai_canvas_ops(
            created.space_id,
            "ai",
            None,
            CanvasOps {
                update_shapes: vec![CanvasShapeUpdate {
                    title: None,
                    id: sid,
                    x: None,
                    y: None,
                    width: None,
                    height: None,
                    angle: None,
                    look: Some(CanvasLookPatch {
                        gradient: None,
                        opacity: Some(50),
                        ..CanvasLookPatch::default()
                    }),
                    layer: None,
                    label: None,
                }],
                ..CanvasOps::default()
            },
            &rough,
            now,
        )
        .unwrap();
        let look = lib
            .document(created.space_id)
            .unwrap()
            .shape(sid)
            .unwrap()
            .look();
        assert_eq!(look.opacity, 50);
        assert_eq!(look.stroke, InkColor::Red);
        assert_eq!(look.fill, Fill::Hatch);
        assert_eq!(look.fill_color, InkColor::Blue);
        assert_eq!(look.width, InkWidth::Bold);
        assert_eq!(look.dash, Dash::Dashed);
        assert_eq!(look.rough, Rough::Full);
        assert!(look.round);
    }

    #[test]
    fn ai_canvas_stacks_shapes_under_edges_under_nodes_and_moves_layers_and_edge_ends() {
        let now = Timestamp::from_millis(7000);
        let mut lib = fresh_lib();
        let node = |key: &str, x: f32| CanvasNodeSpec {
            height: None,
            fill: None,
            key: Some(key.into()),
            x,
            y: 40.0,
            width: 240.0,
            border: None,
            markdown: key.into(),
            layer: None,
            image: None,
            alt: String::new(),
            card: None,
        };
        let band = |key: &str, layer| CanvasShapeSpec {
            title: String::new(),
            key: Some(key.into()),
            kind: ShapeKind::Rectangle,
            x: -20.0,
            y: 0.0,
            width: 800.0,
            height: 200.0,
            angle: 0.0,
            look: Look {
                fill: Fill::Solid,
                ..Look::default()
            },
            layer,
            label: None,
        };
        let target = |id: &str| CanvasEdgeEndSpec::Target {
            id: id.into(),
            side: BoxSide::Right,
            prefer_shape: false,
        };
        let created = lib
            .create_ai_canvas(
                Some("Layers"),
                CanvasSpec {
                    nodes: vec![node("a", 0.0), node("b", 400.0)],
                    shapes: vec![band("band", None)],
                    edges: vec![CanvasEdgeSpec {
                        key: Some("ab".into()),
                        from: target("a"),
                        from_head: Head::None,
                        to: CanvasEdgeEndSpec::Target {
                            id: "b".into(),
                            side: BoxSide::Left,
                            prefer_shape: false,
                        },
                        to_head: Head::Arrow,
                        label: String::new(),
                        line: LineStyle::Straight,
                        look: Look::default(),
                        layer: None,
                    }],
                },
                "ai",
                &[],
                &rough,
                now,
            )
            .unwrap();
        let (a, b) = (created.node_ids[0].1, created.node_ids[1].1);
        let shape = created.shape_ids[0].1;
        let (key, edge) = created.edge_ids[0].clone();
        assert_eq!(
            key.as_deref(),
            Some("ab"),
            "an edge comes back with its key"
        );
        let seqs = |lib: &Library<Vec<Vec<Change>>>| {
            let doc = lib.document(created.space_id).unwrap();
            (
                doc.shape(shape).unwrap().seq(),
                doc.connection(edge).unwrap().seq(),
                doc.textbox(a)
                    .unwrap()
                    .seq()
                    .min(doc.textbox(b).unwrap().seq()),
            )
        };
        let (s, e, n) = seqs(&lib);
        assert!(
            s < e && e < n,
            "the band paints under the edge, and the edge under the nodes"
        );

        // A band added later lands on top unless it asks for the back.
        let updated = lib
            .apply_ai_canvas_ops(
                created.space_id,
                "ai",
                None,
                CanvasOps {
                    add_shapes: vec![band("under", Some(CanvasLayer::Back))],
                    update_edges: vec![CanvasEdgeUpdate {
                        id: edge,
                        label: None,
                        tint: None,
                        from_head: None,
                        to_head: None,
                        line: None,
                        from: None,
                        to: None,
                        from_side: Some(BoxSide::Bottom),
                        to_side: None,
                        look: Some(CanvasLookPatch {
                            gradient: None,
                            dash: Some(Dash::Dashed),
                            ..CanvasLookPatch::default()
                        }),
                        layer: None,
                    }],
                    ..CanvasOps::default()
                },
                &rough,
                now,
            )
            .unwrap();
        let under = updated.added_shapes[0].1;
        let doc = lib.document(created.space_id).unwrap();
        let lowest = doc
            .boxes()
            .map(|t| t.seq())
            .chain(doc.shapes().map(|s| s.seq()))
            .chain(doc.connections().map(|c| c.seq()))
            .min();
        assert_eq!(
            Some(doc.shape(under).unwrap().seq()),
            lowest,
            "layer back sends it under all"
        );
        let line = doc.connection(edge).unwrap();
        assert_eq!(
            line.from().at,
            EndAt::Box {
                textbox: a,
                side: BoxSide::Bottom
            },
            "a side alone moves the end around its node"
        );
        assert_eq!(
            line.look().dash,
            Dash::Dashed,
            "and the edge restyles in place"
        );

        // A mistyped id names the one it most likely meant.
        let typo = {
            let mut raw = a.to_string();
            let last = raw.pop().unwrap();
            raw.push(if last == '0' { '1' } else { '0' });
            BoxId::parse_str(&raw).unwrap()
        };
        let err = lib
            .apply_ai_canvas_ops(
                created.space_id,
                "ai",
                None,
                CanvasOps {
                    update_nodes: vec![CanvasNodeUpdate {
                        height: None,
                        fill: None,
                        id: typo,
                        x: Some(10.0),
                        y: None,
                        width: None,
                        border: None,
                        markdown: None,
                        layer: None,
                        alt: None,
                        card: None,
                        card_color: None,
                    }],
                    ..CanvasOps::default()
                },
                &rough,
                now,
            )
            .unwrap_err();
        assert_eq!(
            err,
            AiNoteError::InvalidOp(format!("node {typo} not found; did you mean {a}?"))
        );
    }

    #[test]
    fn a_shape_label_is_a_centred_node_grouped_with_it_that_follows_it() {
        let now = Timestamp::from_millis(8000);
        let mut lib = fresh_lib();
        let shape = |label: Option<ShapeLabel>| CanvasShapeSpec {
            title: String::new(),
            key: Some("db".into()),
            kind: ShapeKind::Rectangle,
            x: 0.0,
            y: 0.0,
            width: 400.0,
            height: 200.0,
            angle: 0.0,
            look: Look::default(),
            layer: Some(CanvasLayer::Back),
            label,
        };
        let label = |text: &str, at| ShapeLabel {
            markdown: text.into(),
            at,
        };
        let created = lib
            .create_ai_canvas(
                Some("Labels"),
                CanvasSpec {
                    shapes: vec![shape(Some(label("Backend", LabelAt::Middle)))],
                    ..CanvasSpec::default()
                },
                "ai",
                &[],
                &rough,
                now,
            )
            .unwrap();
        let (sid, lid) = created.shape_labels[0];
        let doc = lib.document(created.space_id).unwrap();
        let node = doc.textbox(lid).unwrap();
        // "Backend" is 49 wide and 22 tall by the rough measure; its box
        // fits it, narrower than a box may be dragged to, and centres on
        // the shape.
        assert_eq!(node.origin(), [175.5, 89.0]);
        assert_eq!(node.width(), 51.0);
        assert!(node.width() < TextBox::MIN_WIDTH);
        assert!(node.border().is_none());
        assert!(node.group().is_some());
        assert_eq!(node.group(), doc.shape(sid).unwrap().group());
        assert_eq!(shape_label(doc, sid), Some(lid));
        // Sent to the back with its shape, it still paints just above it.
        assert!(node.seq() > doc.shape(sid).unwrap().seq());
        assert!(created.node_ids.is_empty());

        // Moving the shape takes its label along; a new label at the top
        // takes the same node.
        let update = |x, label| CanvasShapeUpdate {
            title: None,
            id: sid,
            x,
            y: None,
            width: None,
            height: None,
            angle: None,
            look: None,
            layer: None,
            label,
        };
        let ops = |upd| CanvasOps {
            update_shapes: vec![upd],
            ..CanvasOps::default()
        };
        let space = created.space_id;
        lib.apply_ai_canvas_ops(
            space,
            "ai",
            None,
            ops(update(Some(100.0), None)),
            &rough,
            now,
        )
        .unwrap();
        let doc = lib.document(space).unwrap();
        assert_eq!(doc.textbox(lid).unwrap().origin(), [275.5, 89.0]);
        let top = Some(label("Services", LabelAt::Top));
        let updated = lib
            .apply_ai_canvas_ops(space, "ai", None, ops(update(None, top)), &rough, now)
            .unwrap();
        assert_eq!(updated.shape_labels, vec![(sid, lid)]);
        let doc = lib.document(space).unwrap();
        assert_eq!(doc.textbox(lid).unwrap().origin(), [272.0, 12.0]);
        // It stays at the top when the shape moves again.
        lib.apply_ai_canvas_ops(space, "ai", None, ops(update(Some(0.0), None)), &rough, now)
            .unwrap();
        let doc = lib.document(space).unwrap();
        assert_eq!(doc.textbox(lid).unwrap().origin(), [172.0, 12.0]);

        // An empty label removes it; removing the shape removes its label.
        let empty = Some(label(" ", LabelAt::Middle));
        lib.apply_ai_canvas_ops(space, "ai", None, ops(update(None, empty)), &rough, now)
            .unwrap();
        assert!(lib.document(space).unwrap().textbox(lid).is_none());
        let again = Some(label("Backend", LabelAt::Middle));
        let updated = lib
            .apply_ai_canvas_ops(space, "ai", None, ops(update(None, again)), &rough, now)
            .unwrap();
        let (_, lid) = updated.shape_labels[0];
        let remove = CanvasOps {
            remove_shapes: vec![sid],
            ..CanvasOps::default()
        };
        lib.apply_ai_canvas_ops(space, "ai", None, remove, &rough, now)
            .unwrap();
        let doc = lib.document(space).unwrap();
        assert!(doc.textbox(lid).is_none());
        assert_eq!(doc.boxes().count(), 0);
    }

    #[test]
    fn a_colour_or_a_move_keeps_a_shapes_size_and_a_new_size_grows_it() {
        let now = Timestamp::from_millis(8000);
        let mut lib = fresh_lib();
        // Measured small when it was made, as a shape the user sized by
        // hand: its label needs more room by the rough measure.
        let tiny = |_: &Document, _: BoxId| [10.0_f32, 10.0];
        let created = lib
            .create_ai_canvas(
                Some("Sized"),
                CanvasSpec {
                    shapes: vec![CanvasShapeSpec {
                        title: String::new(),
                        key: Some("q".into()),
                        kind: ShapeKind::Diamond,
                        x: 0.0,
                        y: 0.0,
                        width: 80.0,
                        height: 50.0,
                        angle: 0.0,
                        look: Look::default(),
                        layer: None,
                        label: Some(ShapeLabel {
                            markdown: "Is the whole thing valid?".into(),
                            at: LabelAt::Middle,
                        }),
                    }],
                    ..CanvasSpec::default()
                },
                "ai",
                &[],
                &tiny,
                now,
            )
            .unwrap();
        let space = created.space_id;
        let (sid, _) = created.shape_labels[0];
        let rect = |lib: &Library<Vec<Vec<Change>>>| {
            let shape = lib.document(space).unwrap().shape(sid).unwrap().clone();
            (shape.at(), shape.size())
        };
        let sized = rect(&lib);
        assert_eq!(sized.1, [80.0, 50.0]);
        // Text wraps at its box's width, as the real measure has it.
        let wrapped = |doc: &Document, id: BoxId| {
            let [wide, _] = rough(doc, id);
            let room = doc.textbox(id).map_or(wide, TextBox::width);
            [wide.min(room), (wide / room).ceil().max(1.0) * 22.0]
        };
        let rough = wrapped;
        let update =
            |width: Option<f32>, look: Option<CanvasLookPatch>, x: Option<f32>| CanvasOps {
                update_shapes: vec![CanvasShapeUpdate {
                    title: None,
                    id: sid,
                    x,
                    y: None,
                    width,
                    height: None,
                    angle: None,
                    look,
                    layer: None,
                    label: None,
                }],
                ..CanvasOps::default()
            };
        let blue = CanvasLookPatch {
            stroke: Some(InkColor::Tint(crate::Tint::ALL[6])),
            ..CanvasLookPatch::default()
        };
        lib.apply_ai_canvas_ops(
            space,
            "ai",
            None,
            update(None, Some(blue), None),
            &rough,
            now,
        )
        .unwrap();
        assert_eq!(rect(&lib), sized, "a colour keeps the size and place");
        let doc = lib.document(space).unwrap();
        assert!(shape_label(doc, sid).is_some(), "the label stays its label");
        lib.apply_ai_canvas_ops(
            space,
            "ai",
            None,
            update(None, None, Some(30.0)),
            &rough,
            now,
        )
        .unwrap();
        assert_eq!(rect(&lib).1, sized.1, "a move keeps the size");
        // A new size is checked against the label, and grows to fit it.
        lib.apply_ai_canvas_ops(
            space,
            "ai",
            None,
            update(Some(60.0), None, None),
            &rough,
            now,
        )
        .unwrap();
        assert!(rect(&lib).1[0] > 80.0, "{:?}", rect(&lib));
    }

    #[test]
    fn a_removal_reports_the_lines_and_label_it_took() {
        let now = Timestamp::from_millis(8000);
        let mut lib = fresh_lib();
        let node = |key: &str, x| CanvasNodeSpec {
            height: None,
            fill: None,
            key: Some(key.into()),
            x,
            y: 0.0,
            width: 200.0,
            border: None,
            markdown: key.into(),
            layer: None,
            image: None,
            alt: String::new(),
            card: None,
        };
        let edge = |from: &str, from_shape, to: &str, to_shape| CanvasEdgeSpec {
            key: None,
            from: CanvasEdgeEndSpec::Target {
                id: from.into(),
                side: BoxSide::Right,
                prefer_shape: from_shape,
            },
            from_head: Head::None,
            to: CanvasEdgeEndSpec::Target {
                id: to.into(),
                side: BoxSide::Left,
                prefer_shape: to_shape,
            },
            to_head: Head::Arrow,
            label: String::new(),
            line: LineStyle::Straight,
            look: Look::plain_line(InkColor::Tint(Tint::Text)),
            layer: None,
        };
        let spec = CanvasSpec {
            nodes: vec![node("in", 0.0), node("out", 800.0), node("log", 800.0)],
            shapes: vec![CanvasShapeSpec {
                title: String::new(),
                key: Some("gate".into()),
                kind: ShapeKind::Diamond,
                x: 400.0,
                y: 0.0,
                width: 200.0,
                height: 120.0,
                angle: 0.0,
                look: Look::default(),
                layer: None,
                label: Some(ShapeLabel {
                    markdown: "Ok?".into(),
                    at: LabelAt::Middle,
                }),
            }],
            edges: vec![
                edge("in", false, "gate", true),
                edge("gate", true, "out", false),
                edge("in", false, "log", false),
            ],
        };
        let created = lib
            .create_ai_canvas(Some("Gate"), spec, "ai", &[], &rough, now)
            .unwrap();
        let space = created.space_id;
        let (sid, lid) = created.shape_labels[0];
        let lines: Vec<ConnectionId> = created.edge_ids.iter().map(|(_, id)| *id).collect();

        let updated = lib
            .apply_ai_canvas_ops(
                space,
                "ai",
                None,
                CanvasOps {
                    remove_shapes: vec![sid],
                    ..CanvasOps::default()
                },
                &rough,
                now,
            )
            .unwrap();
        assert_eq!(updated.removed.shapes, vec![sid]);
        assert_eq!(updated.removed.edges, vec![lines[0], lines[1]]);
        assert_eq!(updated.removed.label_nodes, vec![lid]);
        assert!(updated.removed.nodes.is_empty());
        let doc = lib.document(space).unwrap();
        assert_eq!(doc.connections().count(), 1);

        // A named line and a node's own lines are reported too, once each.
        let input = created.node_ids[0].1;
        let updated = lib
            .apply_ai_canvas_ops(
                space,
                "ai",
                None,
                CanvasOps {
                    remove_edges: vec![lines[2]],
                    remove_nodes: vec![input],
                    ..CanvasOps::default()
                },
                &rough,
                now,
            )
            .unwrap();
        assert_eq!(updated.removed.edges, vec![lines[2]]);
        assert_eq!(updated.removed.nodes, vec![input]);

        // An id the note doesn't hold (here, ones this call's predecessors
        // removed) fails the call, and nothing else in it is applied.
        let out = created.node_ids[1].1;
        for stale in [
            CanvasOps {
                remove_nodes: vec![out, input],
                ..CanvasOps::default()
            },
            CanvasOps {
                remove_edges: vec![lines[2]],
                ..CanvasOps::default()
            },
            CanvasOps {
                remove_shapes: vec![sid],
                ..CanvasOps::default()
            },
        ] {
            let err = lib
                .apply_ai_canvas_ops(space, "ai", None, stale, &rough, now)
                .unwrap_err();
            assert!(format!("{err:?}").contains("not found"), "{err:?}");
        }
        assert!(lib.document(space).unwrap().textbox(out).is_some());
    }

    fn test_image() -> Image {
        Image {
            hash: crate::ImageHash::from_bytes([7; 32]),
            size: crate::PixelSize {
                width: std::num::NonZeroU32::new(1280).unwrap(),
                height: std::num::NonZeroU32::new(720).unwrap(),
            },
        }
    }

    #[test]
    fn ai_images_land_with_alt_text_on_pages_and_canvases() {
        let now = Timestamp::from_millis(9000);
        let mut lib = fresh_lib();
        let mut blocks = parse_markdown("# Shots");
        blocks.push(ParsedBlock::image(
            test_image(),
            600.0,
            "  The login
screen ",
        ));
        let (page, ids) = lib
            .create_ai_page(Some("Shots"), blocks, "ai", &[], now)
            .unwrap();
        let doc = lib.document(page).unwrap();
        let image = doc.block(ids[1]).unwrap();
        assert!(image.kind().is_image());
        assert_eq!(image.alt(), "The login screen");

        // An insert before the image, then new alt text, in one call.
        let more = vec![ParsedBlock::image(test_image(), 300.0, "Second")];
        let touched = lib
            .apply_ai_page_ops(
                page,
                "ai",
                None,
                vec![
                    PageOp::InsertBlocks {
                        at: InsertAt::Before(ids[1]),
                        blocks: more,
                    },
                    PageOp::SetAlt {
                        block_id: ids[1],
                        alt: "Login".into(),
                    },
                ],
                now,
            )
            .unwrap();
        let doc = lib.document(page).unwrap();
        assert_eq!(doc.block(touched.added[0]).unwrap().alt(), "Second");
        assert_eq!(doc.block(ids[1]).unwrap().alt(), "Login");
        let text_block = ids[0];
        let refused = lib.apply_ai_page_ops(
            page,
            "ai",
            None,
            vec![PageOp::SetAlt {
                block_id: text_block,
                alt: "no".into(),
            }],
            now,
        );
        assert!(refused.is_err());

        // A canvas image node, then its alt text changed.
        let spec = CanvasSpec {
            nodes: vec![CanvasNodeSpec {
                height: None,
                fill: None,
                key: Some("shot".into()),
                x: 0.0,
                y: 0.0,
                width: 400.0,
                border: None,
                markdown: String::new(),
                layer: None,
                image: Some(test_image()),
                alt: "Dashboard".into(),
                card: None,
            }],
            ..CanvasSpec::default()
        };
        let created = lib
            .create_ai_canvas(Some("Board"), spec, "ai", &[], &rough, now)
            .unwrap();
        let node = created.node_ids[0].1;
        let alt_of = |lib: &Library<Vec<Vec<Change>>>| {
            let doc = lib.document(created.space_id).unwrap();
            let ix = doc.box_blocks(node).unwrap().start;
            doc.get(ix).unwrap().alt().to_owned()
        };
        assert_eq!(alt_of(&lib), "Dashboard");
        let update = |alt: &str| CanvasOps {
            update_nodes: vec![CanvasNodeUpdate {
                height: None,
                fill: None,
                id: node,
                x: None,
                y: None,
                width: None,
                border: None,
                markdown: None,
                layer: None,
                alt: Some(alt.into()),
                card: None,
                card_color: None,
            }],
            ..CanvasOps::default()
        };
        lib.apply_ai_canvas_ops(created.space_id, "ai", None, update("Sales"), &rough, now)
            .unwrap();
        assert_eq!(alt_of(&lib), "Sales");
    }

    /// The ids of box `id`'s blocks, with their kinds and texts.
    fn box_blocks_of(
        lib: &Library<Vec<Vec<Change>>>,
        space: SpaceId,
        id: BoxId,
    ) -> Vec<(BlockId, BlockKind, String)> {
        let doc = lib.document(space).unwrap();
        doc.box_blocks(id)
            .unwrap()
            .filter_map(|ix| doc.get(ix))
            .map(|b| (b.id(), b.kind(), b.text().to_owned()))
            .collect()
    }

    /// A canvas with one text node holding `markdown`, and a stroke drawn
    /// on each of its blocks.
    fn inked_box(markdown: &str, now: Timestamp) -> (Library<Vec<Vec<Change>>>, SpaceId, BoxId) {
        let mut lib = fresh_lib();
        let created = lib
            .create_ai_canvas(
                Some("Deck"),
                CanvasSpec {
                    nodes: vec![CanvasNodeSpec {
                        height: None,
                        fill: None,
                        key: Some("n1".into()),
                        x: 0.0,
                        y: 0.0,
                        width: 280.0,
                        border: None,
                        markdown: markdown.into(),
                        layer: None,
                        image: None,
                        alt: String::new(),
                        card: None,
                    }],
                    ..CanvasSpec::default()
                },
                "ai",
                &[],
                &rough,
                now,
            )
            .unwrap();
        let (space, id) = (created.space_id, created.node_ids[0].1);
        for (block, _, _) in box_blocks_of(&lib, space, id) {
            lib.edit(
                space,
                Selected::Nothing,
                Edit::AddStroke {
                    anchor: InkAnchor::Text { block, at: 2 },
                    width: InkWidth::Fine,
                    color: InkColor::Ink,
                    points: vec![[1., 1.], [5., 5.]],
                },
                now,
            )
            .unwrap();
        }
        (lib, space, id)
    }

    fn new_text(id: BoxId, markdown: &str) -> CanvasOps {
        CanvasOps {
            update_nodes: vec![CanvasNodeUpdate {
                height: None,
                fill: None,
                id,
                x: None,
                y: None,
                width: None,
                border: None,
                markdown: Some(markdown.into()),
                layer: None,
                alt: None,
                card: None,
                card_color: None,
            }],
            ..CanvasOps::default()
        }
    }

    #[test]
    fn cards_replaced_by_cards_like_none_of_them_leave_new_cards_holding_the_ink() {
        let now = Timestamp::from_millis(8000);
        for (old, new, count) in [
            (
                "?? Capital of France?\nParis",
                "?? Boiling point of water?\n100 °C",
                1,
            ),
            (
                "?? Capital of France?\nParis\n\n?? Two plus two?\nFour",
                "?? Boiling point of water?\n100 °C\n\n?? Largest ocean?\nPacific",
                2,
            ),
        ] {
            let (mut lib, space, id) = inked_box(old, now);
            let before: Vec<BlockId> = box_blocks_of(&lib, space, id)
                .into_iter()
                .map(|(b, _, _)| b)
                .collect();
            lib.apply_ai_canvas_ops(space, "ai", None, new_text(id, new), &rough, now)
                .unwrap();
            let after = box_blocks_of(&lib, space, id);
            assert_eq!(after.len(), count, "{after:?}");
            assert!(
                after
                    .iter()
                    .all(|(b, kind, _)| *kind == BlockKind::Card && !before.contains(b))
            );
            assert!(after[0].2.starts_with("Boiling point"), "{after:?}");
            // The ink moved to the first new card.
            let doc = lib.document(space).unwrap();
            assert_eq!(doc.strokes().len(), count);
            for stroke in doc.strokes() {
                assert_eq!(
                    stroke.anchor().point().map(|at| at.block),
                    Some(after[0].0),
                    "{:?}",
                    stroke.anchor()
                );
            }
            // And undo brings the old cards back.
            lib.undo(space, now);
            let back: Vec<BlockId> = box_blocks_of(&lib, space, id)
                .into_iter()
                .map(|(b, _, _)| b)
                .collect();
            assert_eq!(back, before);
        }
    }

    #[test]
    fn a_shape_label_holding_a_card_rewritten_wholesale_keeps_its_label() {
        let now = Timestamp::from_millis(8000);
        let mut lib = fresh_lib();
        let label = |text: &str| ShapeLabel {
            markdown: text.into(),
            at: LabelAt::Middle,
        };
        let created = lib
            .create_ai_canvas(
                Some("Labels"),
                CanvasSpec {
                    shapes: vec![CanvasShapeSpec {
                        title: String::new(),
                        key: Some("db".into()),
                        kind: ShapeKind::Rectangle,
                        x: 0.0,
                        y: 0.0,
                        width: 400.0,
                        height: 200.0,
                        angle: 0.0,
                        look: Look::default(),
                        layer: None,
                        label: Some(label("?? Capital of France?\nParis")),
                    }],
                    ..CanvasSpec::default()
                },
                "ai",
                &[],
                &rough,
                now,
            )
            .unwrap();
        let (sid, lid) = created.shape_labels[0];
        let space = created.space_id;
        assert_eq!(box_blocks_of(&lib, space, lid)[0].1, BlockKind::Card);
        let ops = CanvasOps {
            update_shapes: vec![CanvasShapeUpdate {
                title: None,
                id: sid,
                x: None,
                y: None,
                width: None,
                height: None,
                angle: None,
                look: None,
                layer: None,
                label: Some(label("?? Boiling point of water?\n100 °C")),
            }],
            ..CanvasOps::default()
        };
        lib.apply_ai_canvas_ops(space, "ai", None, ops, &rough, now)
            .unwrap();
        let after = box_blocks_of(&lib, space, lid);
        assert_eq!(after.len(), 1, "{after:?}");
        assert!(after[0].2.starts_with("Boiling point"), "{after:?}");
    }
}
