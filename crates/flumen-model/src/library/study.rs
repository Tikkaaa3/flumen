//! What studying keeps about each card: an FSRS schedule per card and cloze,
//! whether the card is suspended, and what a removed card had, so undo, a
//! cut and paste, or a move to another note brings it back whole.

use std::collections::{BTreeMap, HashMap};

use super::{Change, Library, Persist, changes, notes, prune_card_study};
use crate::day::Day;
use crate::document::{
    BlockKind, Copied, Document, Point, RecordId, Records, Selected, Selection, Tx,
};
use crate::edit::Class;
use crate::fsrs::CardSchedule;
use crate::id::{BlockId, BoxId, SpaceId};
use crate::review::{CardRef, Grade, Review, Sight, StudyItems};
use crate::space::{Layout, Space};
use crate::textbox::TextBox;
use crate::time::Timestamp;

/// Where a card stands for study today.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CardStatus {
    /// Never graded.
    New,
    /// Its schedule is due today or earlier.
    Due,
    /// Its schedule is after today.
    Later,
    /// Left out of study until it is turned back on.
    Suspended,
}

/// What one grade did to a card's stored schedule, so undo can put it back.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct GradeStep {
    pub card: CardRef,
    /// The schedule stored under exactly this card and cloze before, if any.
    pub before: Option<CardSchedule>,
    /// The schedule written, or `None` when the grade left it alone.
    pub wrote: Option<CardSchedule>,
}

/// Blocks copied with the study state of their cards, for a paste inside
/// Flumen.
#[derive(Clone, PartialEq, Debug)]
pub struct CopiedBlocks {
    blocks: Vec<CopiedBlock>,
}

#[derive(Clone, PartialEq, Debug)]
struct CopiedBlock {
    copy: Copied,
    kept: Kept,
}

impl CopiedBlocks {
    /// How many blocks it holds.
    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}

/// A card's study state apart from its block id.
#[derive(Clone, Default, PartialEq, Debug)]
struct Kept {
    schedules: Vec<CardSchedule>,
    suspended: bool,
}

impl Kept {
    fn is_empty(&self) -> bool {
        self.schedules.is_empty() && !self.suspended
    }
}

/// Every card's study state.
#[derive(Default, Clone)]
pub(super) struct CardStudy {
    schedules: BTreeMap<(BlockId, u16), CardSchedule>,
    suspended: BTreeMap<BlockId, SpaceId>,
    /// What each card removed since launch had, by its block, for when undo
    /// or redo brings the block back.
    removed: HashMap<BlockId, Kept>,
}

impl CardStudy {
    pub(super) fn new(schedules: Vec<CardSchedule>, suspended: Vec<(SpaceId, BlockId)>) -> Self {
        CardStudy {
            schedules: schedules
                .into_iter()
                .map(|schedule| ((schedule.block, schedule.cloze), schedule))
                .collect(),
            suspended: suspended
                .into_iter()
                .map(|(space, block)| (block, space))
                .collect(),
            removed: HashMap::new(),
        }
    }

    /// The schedule a card's cloze studies by: its own, or else the card's
    /// cloze 0 one, which a card had before clozes had schedules of their
    /// own.
    fn schedule(&self, block: BlockId, cloze: u16) -> Option<&CardSchedule> {
        self.schedules
            .get(&(block, cloze))
            .or_else(|| self.schedules.get(&(block, 0)))
    }

    fn of_block(&self, block: BlockId) -> impl Iterator<Item = &CardSchedule> + '_ {
        self.schedules
            .range((block, 0)..=(block, u16::MAX))
            .map(|(_, schedule)| schedule)
    }

    fn kept(&self, block: BlockId) -> Kept {
        Kept {
            schedules: self.of_block(block).copied().collect(),
            suspended: self.suspended.contains_key(&block),
        }
    }

    /// Writes `kept` for `block` in `space`, as changes.
    fn put(&mut self, space: SpaceId, block: BlockId, kept: Kept, batch: &mut Vec<Change>) {
        for schedule in kept.schedules {
            let schedule = CardSchedule {
                block,
                space,
                ..schedule
            };
            self.schedules.insert((block, schedule.cloze), schedule);
            batch.push(Change::CardSchedule(schedule));
        }
        if kept.suspended {
            self.suspended.insert(block, space);
            batch.push(Change::CardSuspended {
                space,
                block,
                on: true,
            });
        }
    }

    /// Takes away `block`'s state, as changes, and returns it.
    fn take(&mut self, space: SpaceId, block: BlockId, batch: &mut Vec<Change>) -> Kept {
        let kept = self.kept(block);
        for schedule in &kept.schedules {
            self.schedules.remove(&(block, schedule.cloze));
            batch.push(Change::CardScheduleRemoved {
                space,
                block,
                cloze: schedule.cloze,
            });
        }
        if self.suspended.remove(&block).is_some() {
            batch.push(Change::CardSuspended {
                space,
                block,
                on: false,
            });
        }
        kept
    }

    /// Forgets a block whose rows go with its note.
    pub(super) fn forget_block(&mut self, block: BlockId) {
        let clozes: Vec<u16> = self.of_block(block).map(|s| s.cloze).collect();
        for cloze in clozes {
            self.schedules.remove(&(block, cloze));
        }
        self.suspended.remove(&block);
        self.removed.remove(&block);
    }

    /// Forgets every card of a note deleted for good.
    pub(super) fn forget_space(&mut self, space: SpaceId) {
        self.schedules.retain(|_, schedule| schedule.space != space);
        self.suspended.retain(|_, of| *of != space);
    }

    /// Keeps the study state of each block in `records` that stopped being
    /// a card, removing its rows, and brings it back for each that is a card
    /// again, as undo or redo bring a block back with its id.
    pub(super) fn follow(
        &mut self,
        document: &Document,
        records: &Records,
        batch: &mut Vec<Change>,
    ) {
        let space = document.space();
        for record in records {
            let RecordId::Block(id) = record.id() else {
                continue;
            };
            let is_card = document
                .block(id)
                .is_some_and(|block| block.kind() == BlockKind::Card);
            if is_card {
                if let Some(kept) = self.removed.remove(&id) {
                    self.put(space, id, kept, batch);
                }
            } else {
                let kept = self.take(space, id, batch);
                if !kept.is_empty() {
                    self.removed.insert(id, kept);
                }
            }
        }
    }
}

impl<P: Persist> Library<P> {
    /// Whether there are flashcards to study: a card was graded before, or
    /// a note in memory holds one. What offers study waits for it, so
    /// someone who never writes cards isn't shown a way to study them.
    pub fn has_cards(&self) -> bool {
        !self.card_study.schedules.is_empty()
            || self.documents.iter().any(|(id, loaded)| {
                self.spaces.get(id).is_some_and(Space::is_active)
                    && Review::cards(&loaded.document).next().is_some()
            })
    }

    /// The schedule a card's cloze studies by, if it has been graded: its
    /// own, or the card's cloze 0 one until the cloze is graded itself.
    pub fn card_schedule(&self, block: BlockId, cloze: u16) -> Option<&CardSchedule> {
        self.card_study.schedule(block, cloze)
    }

    /// Every schedule kept, by card and cloze: what the user has graded in
    /// any note, whether its text is in memory or not.
    pub fn card_schedules(&self) -> impl Iterator<Item = &CardSchedule> + '_ {
        self.card_study.schedules.values()
    }

    /// Whether `block` is left out of study until it is turned back on.
    pub fn card_suspended(&self, block: BlockId) -> bool {
        self.card_study.suspended.contains_key(&block)
    }

    /// Where `card` stands for study on `today`.
    pub fn card_status(&self, card: CardRef, today: Day) -> CardStatus {
        if self.card_suspended(card.block) {
            return CardStatus::Suspended;
        }
        match self.card_schedule(card.block, card.cloze) {
            None => CardStatus::New,
            Some(schedule) if schedule.is_due(today) => CardStatus::Due,
            Some(_) => CardStatus::Later,
        }
    }

    /// Sorts `cards` for a session on `today`: due ones, then new ones, and
    /// with `all` the rest. Suspended cards are left out.
    pub fn study_items(
        &self,
        cards: impl IntoIterator<Item = CardRef>,
        today: Day,
        all: bool,
    ) -> StudyItems {
        let mut items = StudyItems::default();
        for card in cards {
            match self.card_status(card, today) {
                CardStatus::Due => items.due.push(card),
                CardStatus::New => items.new.push(card),
                CardStatus::Later if all => items.rest.push(card),
                CardStatus::Later | CardStatus::Suspended => {}
            }
        }
        items
    }

    /// Every card item of an active note that isn't suspended.
    pub fn studied_items(&self, space: SpaceId) -> Vec<CardRef> {
        self.document(space)
            .filter(|_| self.is_active(space))
            .map(|doc| Review::card_items(space, doc))
            .unwrap_or_default()
            .into_iter()
            .filter(|card| !self.card_suspended(card.block))
            .collect()
    }

    /// Grades `card` as `sight` of it in a session on `today`, storing what
    /// `CardSchedule::after_session_grade` says. `None` when the Space is not
    /// active or the block is not a live card in its loaded document.
    pub fn grade_card(
        &mut self,
        card: CardRef,
        grade: Grade,
        sight: Sight,
        today: Day,
    ) -> Option<GradeStep> {
        if !self.is_live_card(card.space, card.block) {
            return None;
        }
        let key = (card.block, card.cloze);
        let before = self.card_study.schedules.get(&key).copied();
        let wrote = CardSchedule::after_session_grade(
            self.card_study.schedule(card.block, card.cloze),
            sight,
            grade,
            (card.block, card.space, card.cloze),
            today,
        );
        if let Some(next) = wrote {
            self.card_study.schedules.insert(key, next);
            self.commit(vec![Change::CardSchedule(next)]);
        }
        Some(GradeStep {
            card,
            before,
            wrote,
        })
    }

    /// Puts back what a grade replaced: `before`, or no schedule of its own.
    pub fn undo_grade(&mut self, step: GradeStep) -> bool {
        let card = step.card;
        if step.wrote.is_none() || !self.is_live_card(card.space, card.block) {
            return false;
        }
        let key = (card.block, card.cloze);
        let change = match step.before {
            Some(before) => {
                self.card_study.schedules.insert(key, before);
                Change::CardSchedule(before)
            }
            None => {
                self.card_study.schedules.remove(&key);
                Change::CardScheduleRemoved {
                    space: card.space,
                    block: card.block,
                    cloze: card.cloze,
                }
            }
        };
        self.commit(vec![change]);
        true
    }

    /// Leaves `block`, a card of `space`, out of study until it is turned
    /// back on, or turns it back on. Returns whether that changed anything.
    pub fn set_card_suspended(&mut self, space: SpaceId, block: BlockId, on: bool) -> bool {
        if self.previewing(space)
            || !self.is_live_card(space, block)
            || self.card_suspended(block) == on
        {
            return false;
        }
        if on {
            self.card_study.suspended.insert(block, space);
        } else {
            self.card_study.suspended.remove(&block);
        }
        self.commit(vec![Change::CardSuspended { space, block, on }]);
        true
    }

    /// `blocks` of `space` in document order, with their cards' study state,
    /// for a cut or copy that a paste inside Flumen brings back whole. `None`
    /// when the note isn't loaded or none of them is in it.
    pub fn copy_blocks(&self, space: SpaceId, blocks: &[BlockId]) -> Option<CopiedBlocks> {
        let doc = self.document(space)?;
        let mut found: Vec<(usize, BlockId)> = blocks
            .iter()
            .filter_map(|id| Some((doc.index_of(*id)?, *id)))
            .collect();
        found.sort();
        found.dedup();
        let blocks: Vec<CopiedBlock> = found
            .into_iter()
            .filter_map(|(ix, id)| {
                let block = doc.get(ix)?;
                let kept = match block.kind() {
                    BlockKind::Card => self.card_study.kept(id),
                    _ => Kept::default(),
                };
                Some(CopiedBlock {
                    copy: block.copied(),
                    kept,
                })
            })
            .collect();
        (!blocks.is_empty()).then_some(CopiedBlocks { blocks })
    }

    /// Takes `block` out of its note as one undo step, keeping its study
    /// state for undo: a whole block of a note page, or on a note space one
    /// block of a box that holds others. Returns what is selected after: on
    /// a page the caret where the block was, on a note space nothing.
    pub fn remove_block(
        &mut self,
        space: SpaceId,
        block: BlockId,
        now: Timestamp,
    ) -> Option<Selected> {
        if !self.is_editable(space) {
            return None;
        }
        let Library {
            spaces,
            documents,
            tasks,
            sink,
            card_study,
            ..
        } = self;
        let loaded = documents.get_mut(&space)?;
        let ix = loaded.document.index_of(block)?;
        match loaded.document.layout() {
            Layout::Pages => {}
            Layout::Canvas => {
                let textbox = loaded.document.get(ix)?.textbox()?;
                if loaded.document.box_blocks(textbox)?.len() < 2 {
                    return None;
                }
            }
            Layout::Pdf => return None,
        }
        let at = Selected::Text(Selection::caret(Point { block, offset: 0 }));
        let mut tx = Tx::new(&mut loaded.document, now);
        tx.remove_blocks(ix..ix + 1);
        let records = tx.finish();
        let document = &loaded.document;
        let selected = match document.layout() {
            Layout::Pages => {
                let landing = match ix.checked_sub(1).and_then(|before| document.get(before)) {
                    Some(before) => document.clamp(Point {
                        block: before.id(),
                        offset: u32::MAX,
                    }),
                    None => document.start(),
                }?;
                Selected::Text(Selection::caret(landing))
            }
            _ => Selected::Nothing,
        };
        let mut batch = changes(document, &records, tasks, now);
        prune_card_study(document, &records, card_study, &mut batch);
        notes::touched(spaces, document, now, &mut batch);
        sink.persist(batch);
        loaded.history.record(
            document,
            records,
            at,
            selected.clone(),
            Class::Standalone,
            now,
        );
        Some(selected)
    }

    /// Pastes `copied` on a note page at the caret `at`, each block whole
    /// with a new id and its card's study state, as one undo step: in place
    /// of the caret's block when that is an empty paragraph, before it when
    /// the caret is at its start, and after it otherwise. Returns the caret
    /// at the end of the last block pasted.
    pub fn paste_blocks(
        &mut self,
        space: SpaceId,
        at: Point,
        copied: &CopiedBlocks,
        now: Timestamp,
    ) -> Option<Point> {
        if !self.is_editable(space) || copied.is_empty() {
            return None;
        }
        let Library {
            spaces,
            documents,
            tasks,
            sink,
            card_study,
            ..
        } = self;
        let loaded = documents.get_mut(&space)?;
        if loaded.document.layout() != Layout::Pages {
            return None;
        }
        let at = loaded.document.clamp(at)?;
        let ix = loaded.document.index_of(at.block)?;
        let target = loaded.document.get(ix)?;
        let replaces = target.kind() == BlockKind::Paragraph
            && target.text().is_empty()
            && loaded.document.strokes_in(at.block).next().is_none()
            && loaded.document.shapes_in(at.block).next().is_none();
        let before = at.offset == 0 && !replaces;
        let copies: Vec<Copied> = copied.blocks.iter().map(|b| b.copy.clone()).collect();
        let mut tx = Tx::new(&mut loaded.document, now);
        let ids = if before {
            tx.insert_copies_before(ix, copies)
        } else {
            let ids = tx.insert_copies_after(ix, copies);
            if replaces {
                tx.remove_blocks(ix..ix + 1);
            }
            ids
        };
        let records = tx.finish();
        let document = &loaded.document;
        let last = *ids.last()?;
        let caret = document.clamp(Point {
            block: last,
            offset: u32::MAX,
        })?;
        let mut batch = changes(document, &records, tasks, now);
        prune_card_study(document, &records, card_study, &mut batch);
        for (id, block) in ids.iter().zip(&copied.blocks) {
            card_study.put(space, *id, block.kept.clone(), &mut batch);
        }
        notes::touched(spaces, document, now, &mut batch);
        sink.persist(batch);
        loaded.history.record(
            document,
            records,
            Selected::Text(Selection::caret(at)),
            Selected::Text(Selection::caret(caret)),
            Class::Standalone,
            now,
        );
        Some(caret)
    }

    /// Pastes `copied` on a note space as a new box at `origin`, above every
    /// other box, with each card's study state, as one undo step. Returns
    /// the new box.
    pub fn paste_blocks_box(
        &mut self,
        space: SpaceId,
        origin: [f32; 2],
        copied: &CopiedBlocks,
        now: Timestamp,
    ) -> Option<BoxId> {
        if !self.is_editable(space) || copied.is_empty() || !origin.iter().all(|v| v.is_finite()) {
            return None;
        }
        let Library {
            spaces,
            documents,
            tasks,
            sink,
            card_study,
            ..
        } = self;
        let loaded = documents.get_mut(&space)?;
        if loaded.document.layout() != Layout::Canvas {
            return None;
        }
        let copies: Vec<Copied> = copied.blocks.iter().map(|b| b.copy.clone()).collect();
        let mut tx = Tx::new(&mut loaded.document, now);
        let id = tx.add_box_with_width(origin, TextBox::NEW_WIDTH, None, copies);
        let records = tx.finish();
        let document = &loaded.document;
        let ids: Vec<BlockId> = document
            .box_blocks(id)
            .map(|run| {
                run.filter_map(|ix| document.get(ix).map(|b| b.id()))
                    .collect()
            })
            .unwrap_or_default();
        let mut batch = changes(document, &records, tasks, now);
        prune_card_study(document, &records, card_study, &mut batch);
        for (block, copy) in ids.iter().zip(&copied.blocks) {
            card_study.put(space, *block, copy.kept.clone(), &mut batch);
        }
        notes::touched(spaces, document, now, &mut batch);
        sink.persist(batch);
        let picked = Selected::Objects {
            boxes: [id].into(),
            strokes: Default::default(),
            shapes: Default::default(),
            lines: Default::default(),
        };
        loaded.history.record(
            document,
            records,
            Selected::Nothing,
            picked,
            Class::Standalone,
            now,
        );
        Some(id)
    }

    fn is_live_card(&self, space: SpaceId, block: BlockId) -> bool {
        self.is_active(space)
            && self
                .documents
                .get(&space)
                .and_then(|loaded| loaded.document.block(block))
                .is_some_and(|b| b.kind() == BlockKind::Card && b.has_text())
    }
}
