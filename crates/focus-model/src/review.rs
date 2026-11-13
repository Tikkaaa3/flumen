use std::collections::{BTreeSet, VecDeque};

use crate::document::{Block, BlockKind, CardParts, Document};
use crate::id::BlockId;

/// A study run over a document's cards, in a shuffled order. It holds only
/// card ids and reads their text from the document each time, so it writes
/// nothing and follows edits made while it runs.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Review {
    state: State,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum State {
    Up {
        /// The card showing is the front. Never empty.
        queue: VecDeque<BlockId>,
        side: Side,
        /// Cards that left the queue on Got it.
        got: u32,
        /// Cards graded Again at least once, among those Got it or still
        /// queued.
        again: BTreeSet<BlockId>,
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
    GotIt,
    Again,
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
        /// Cards still to Got it, the one showing included.
        left: u32,
        /// Cards graded Again so far.
        again: u32,
        /// Cards in the run: those Got it and those left.
        total: u32,
    },
    Finished {
        total: u32,
        needed_again: u32,
    },
}

impl Review {
    /// The cards a review of `doc` takes, in document order: card blocks
    /// that hold text. On a canvas that is box by box, as blocks are
    /// ordered.
    pub fn cards(doc: &Document) -> impl Iterator<Item = BlockId> + '_ {
        doc.iter()
            .map(|(block, _)| block)
            .filter(|block| is_card(block))
            .map(Block::id)
    }

    /// A review of `doc`'s cards shuffled by `seed`, or `None` when it has
    /// none.
    pub fn start(doc: &Document, seed: u64) -> Option<Review> {
        let mut cards: Vec<BlockId> = Review::cards(doc).collect();
        if cards.is_empty() {
            return None;
        }
        shuffle(&mut cards, seed);
        Some(Review {
            state: State::Up {
                queue: cards.into(),
                side: Side::Question,
                got: 0,
                again: BTreeSet::new(),
            },
        })
    }

    /// Shows the answer. Returns whether what shows changed: `false`
    /// unless the question showed, and `true` with nothing flipped when the
    /// card showing had vanished and was skipped.
    pub fn flip(&mut self, doc: &Document) -> bool {
        if self.settle(doc) {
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

    /// Grades the card showing: Got it drops it, Again sends it to the back
    /// of the queue. Returns whether what shows changed: `false` unless the
    /// answer showed, and `true` with nothing graded when the card showing
    /// had vanished and was skipped.
    pub fn grade(&mut self, doc: &Document, grade: Grade) -> bool {
        if self.settle(doc) {
            return true;
        }
        let State::Up {
            queue,
            side,
            got,
            again,
        } = &mut self.state
        else {
            return false;
        };
        if *side != Side::Answer {
            return false;
        }
        let Some(card) = queue.pop_front() else {
            return false;
        };
        match grade {
            Grade::GotIt => *got += 1,
            Grade::Again => {
                again.insert(card);
                queue.push_back(card);
            }
        }
        *side = Side::Question;
        self.settle(doc);
        true
    }

    /// What shows now, read from `doc`.
    pub fn face<'d>(&mut self, doc: &'d Document) -> Face<'d> {
        self.settle(doc);
        match &self.state {
            State::Up {
                queue,
                side,
                got,
                again,
            } => {
                let text = queue
                    .front()
                    .and_then(|id| doc.block(*id))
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

    /// Skips the cards at the front that are gone from `doc` or are no
    /// longer cards, and finishes when none is left. Returns whether the
    /// card showing changed, so a key meant for it does nothing to the next.
    fn settle(&mut self, doc: &Document) -> bool {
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
            && !doc.block(card).is_some_and(is_card)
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
