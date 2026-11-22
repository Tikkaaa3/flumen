use std::collections::{BTreeSet, VecDeque};

use crate::cloze::{cloze_indices, has_clozes};
use crate::document::{Block, BlockKind, CardParts, Document};
use crate::id::{BlockId, SpaceId};

/// One study item in a review queue: a card block in a specific Space, plus
/// its 1-based cloze deletion index (or `0` for a standard Q/A card).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct CardRef {
    pub space: SpaceId,
    pub block: BlockId,
    pub cloze: u16,
}

/// Outcome of grading one card item in a review run.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct GradedCard {
    pub card: CardRef,
    pub grade: Grade,
    /// True when the same card block still has other cloze items or re-queued
    /// copies left in the queue.
    pub block_still_queued: bool,
}

/// A study run over one or more documents' cards, in a shuffled order. It
/// holds only card references and reads their text from the documents live, so
/// it writes nothing to the documents and follows edits made while it runs.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Review {
    state: State,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum State {
    Up {
        /// The card showing is the front. Never empty.
        queue: VecDeque<CardRef>,
        side: Side,
        /// Cards that left the queue on Hard / Good / Easy.
        got: u32,
        /// Cards graded Again at least once, among those graduated or still
        /// queued.
        again: BTreeSet<CardRef>,
    },
    Finished {
        total: u32,
        needed_again: u32,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Question,
    Answer,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Grade {
    Again,
    Hard,
    Good,
    Easy,
}

impl Grade {
    /// Compatibility alias for `Grade::Good`.
    #[allow(non_upper_case_globals)]
    pub const GotIt: Grade = Grade::Good;

    pub const ALL: [Grade; 4] = [Grade::Again, Grade::Hard, Grade::Good, Grade::Easy];

    pub const fn index(self) -> usize {
        match self {
            Grade::Again => 0,
            Grade::Hard => 1,
            Grade::Good => 2,
            Grade::Easy => 3,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Grade::Again => "Again",
            Grade::Hard => "Hard",
            Grade::Good => "Good",
            Grade::Easy => "Easy",
        }
    }
}

/// What a review shows now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Face<'d> {
    Card {
        side: Side,
        question: &'d str,
        /// Empty for a card with no answer yet. It shows only on the
        /// `Answer` side.
        answer: &'d str,
        /// Cards still to finish, the one showing included.
        left: u32,
        /// Cards graded Again so far.
        again: u32,
        /// Cards in the run: those finished and those left.
        total: u32,
    },
    Finished {
        total: u32,
        needed_again: u32,
    },
}

impl Review {
    /// The card blocks a review of `doc` takes, in document order: card blocks
    /// that hold text. On a canvas that is box by box, as blocks are ordered.
    pub fn cards(doc: &Document) -> impl Iterator<Item = BlockId> + '_ {
        doc.iter()
            .map(|(block, _)| block)
            .filter(|block| is_card(block))
            .map(Block::id)
    }

    /// Every study item in `doc`: each standard card yields one item with
    /// `cloze = 0`, and each cloze card yields one item per distinct cloze
    /// index (`c1`, `c2`, …).
    pub fn card_items(space: SpaceId, doc: &Document) -> Vec<CardRef> {
        let mut items = Vec::new();
        for (block, _) in doc.iter() {
            if !is_card(block) {
                continue;
            }
            let clozes = cloze_indices(block.text());
            if clozes.is_empty() {
                items.push(CardRef {
                    space,
                    block: block.id(),
                    cloze: 0,
                });
            } else {
                for cloze in clozes {
                    items.push(CardRef {
                        space,
                        block: block.id(),
                        cloze,
                    });
                }
            }
        }
        items
    }

    /// A review of `doc`'s cards shuffled by `seed`, or `None` when it has
    /// none.
    pub fn start(doc: &Document, seed: u64) -> Option<Review> {
        let items = Review::card_items(doc.space(), doc);
        Review::start_items(items, seed)
    }

    /// A review over an explicit list of card items (potentially spanning
    /// multiple notes), shuffled by `seed`, or `None` when empty.
    pub fn start_items(mut items: Vec<CardRef>, seed: u64) -> Option<Review> {
        if items.is_empty() {
            return None;
        }
        shuffle(&mut items, seed);
        Some(Review {
            state: State::Up {
                queue: items.into(),
                side: Side::Question,
                got: 0,
                again: BTreeSet::new(),
            },
        })
    }

    /// Shows the answer in a single-document review.
    pub fn flip(&mut self, doc: &Document) -> bool {
        self.flip_in(|space| (space == doc.space()).then_some(doc))
    }

    /// Shows the answer in a multi-document review. Returns whether what shows
    /// changed: `false` unless the question showed, and `true` with nothing
    /// flipped when the card showing had vanished and was skipped.
    pub fn flip_in<'d>(&mut self, docs: impl Fn(SpaceId) -> Option<&'d Document>) -> bool {
        if self.settle_in(&docs) {
            return true;
        }
        match &mut self.state {
            State::Up { side, .. } if *side == Side::Question => {
                *side = Side::Answer;
                true
            }
            _ => false,
        }
    }

    /// Grades the card showing in a single-document review.
    pub fn grade(&mut self, doc: &Document, grade: Grade) -> bool {
        self.grade_in(|space| (space == doc.space()).then_some(doc), grade)
            .is_some()
    }

    /// Grades the card showing in a multi-document review: Hard/Good/Easy
    /// drops it from the queue, Again sends it to the back of the queue.
    /// Returns `Some(None)` if the showing card vanished and was skipped
    /// without grading, `Some(Some(graded))` if a card was graded, or `None`
    /// if nothing changed (e.g., on the question side or already finished).
    pub fn grade_in<'d>(
        &mut self,
        docs: impl Fn(SpaceId) -> Option<&'d Document>,
        grade: Grade,
    ) -> Option<Option<GradedCard>> {
        if self.settle_in(&docs) {
            return Some(None);
        }
        let State::Up {
            queue,
            side,
            got,
            again,
        } = &mut self.state
        else {
            return None;
        };
        if *side != Side::Answer {
            return None;
        }
        let card = queue.pop_front()?;
        match grade {
            Grade::Hard | Grade::Good | Grade::Easy => *got += 1,
            Grade::Again => {
                again.insert(card);
                queue.push_back(card);
            }
        }
        *side = Side::Question;
        self.settle_in(&docs);
        let block_still_queued = match &self.state {
            State::Up { queue, .. } => queue
                .iter()
                .any(|queued| queued.block == card.block && is_live_item(docs(queued.space), *queued)),
            State::Finished { .. } => false,
        };
        Some(Some(GradedCard {
            card,
            grade,
            block_still_queued,
        }))
    }

    /// What shows now in a single-document review.
    pub fn face<'d>(&mut self, doc: &'d Document) -> Face<'d> {
        self.face_in(|space| (space == doc.space()).then_some(doc))
    }

    /// What shows now in a multi-document review.
    pub fn face_in<'d>(&mut self, docs: impl Fn(SpaceId) -> Option<&'d Document>) -> Face<'d> {
        self.settle_in(&docs);
        match &self.state {
            State::Up {
                queue,
                side,
                got,
                again,
            } => {
                let text = queue
                    .front()
                    .and_then(|item| docs(item.space)?.block(item.block))
                    .map_or("", Block::text);
                let parts = CardParts::of(text);
                let left = queue.len() as u32;
                Face::Card {
                    side: *side,
                    question: &text[range(parts.question)],
                    answer: parts.answer.map_or("", |answer| &text[range(answer)]),
                    left,
                    again: again.len() as u32,
                    total: got + left,
                }
            }
            State::Finished {
                total,
                needed_again,
            } => Face::Finished {
                total: *total,
                needed_again: *needed_again,
            },
        }
    }

    /// The currently showing card reference, its `Side`, its `Block`, and its
    /// owning `Document`, after settling any removed/changed cards.
    pub fn current_in<'d>(
        &mut self,
        docs: impl Fn(SpaceId) -> Option<&'d Document>,
    ) -> Option<(CardRef, Side, &'d Block, &'d Document)> {
        self.settle_in(&docs);
        let State::Up { queue, side, .. } = &self.state else {
            return None;
        };
        let card = *queue.front()?;
        let doc = docs(card.space)?;
        let block = doc.block(card.block)?;
        Some((card, *side, block, doc))
    }

    /// Skips the cards at the front that are gone from their document or are
    /// no longer matching cards, and finishes when none is left. Returns
    /// whether the card showing changed, so a key meant for it does nothing to
    /// the next.
    fn settle_in<'d>(&mut self, docs: &impl Fn(SpaceId) -> Option<&'d Document>) -> bool {
        let State::Up {
            queue,
            side,
            got,
            again,
        } = &mut self.state
        else {
            return false;
        };
        let mut skipped = false;
        while let Some(&card) = queue.front()
            && !is_live_item(docs(card.space), card)
        {
            again.remove(&card);
            queue.pop_front();
            *side = Side::Question;
            skipped = true;
        }
        if queue.is_empty() {
            let (total, needed_again) = (*got, again.len() as u32);
            self.state = State::Finished {
                total,
                needed_again,
            };
        }
        skipped
    }
}

fn is_card(block: &Block) -> bool {
    block.kind() == BlockKind::Card && block.has_text()
}

fn is_live_item(doc: Option<&Document>, card: CardRef) -> bool {
    let Some(block) = doc.and_then(|doc| doc.block(card.block)) else {
        return false;
    };
    if !is_card(block) {
        return false;
    }
    if card.cloze == 0 {
        !has_clozes(block.text())
    } else {
        cloze_indices(block.text()).contains(&card.cloze)
    }
}

fn range(r: std::ops::Range<u32>) -> std::ops::Range<usize> {
    r.start as usize..r.end as usize
}

/// Fisher-Yates driven by splitmix64, so a seed gives the same order on
/// every machine.
fn shuffle<T>(items: &mut [T], seed: u64) {
    let mut state = seed;
    for i in (1..items.len()).rev() {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        let j = (z % (i as u64 + 1)) as usize;
        items.swap(i, j);
    }
}
