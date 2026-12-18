use std::collections::HashMap;

use crate::cloze::{cloze_indices, has_clozes};
use crate::document::{Block, BlockKind, CardParts, Document};
use crate::id::{BlockId, SpaceId};
use crate::time::Timestamp;

/// How long a card you miss waits before it comes back, in minutes.
pub const AGAIN_STEP_MINUTES: u32 = 1;
/// How long a new card graded Hard waits before it comes back once more,
/// in minutes.
pub const LEARN_STEP_MINUTES: u32 = 10;

const MINUTE_MS: i64 = 60_000;

/// One study item in a review queue: a card block in a specific Space, plus
/// its 1-based cloze deletion index (or `0` for a standard Q/A card).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct CardRef {
    pub space: SpaceId,
    pub block: BlockId,
    pub cloze: u16,
}

/// Whether a grade is the first sight of a card in its session, or a repeat
/// of one that came back. `new` says the card had no schedule when the
/// session started.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sight {
    First,
    Repeat { new: bool },
}

/// Outcome of grading one card item in a review run.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct GradedCard {
    pub card: CardRef,
    pub grade: Grade,
    pub sight: Sight,
}

/// What a grade does to the card showing within its session: it comes back
/// after a short step, or it is done for the session and moves to days.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Minutes(u32),
    Graduates,
}

/// The cards a study session takes. Due cards come first, then new ones,
/// then the rest (only "Study all" has any), each part shuffled.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct StudyItems {
    /// Cards with a schedule that is due.
    pub due: Vec<CardRef>,
    /// Cards with no schedule yet. They take the learning steps.
    pub new: Vec<CardRef>,
    /// Cards with a schedule that is not due.
    pub rest: Vec<CardRef>,
}

impl StudyItems {
    pub fn is_empty(&self) -> bool {
        self.due.is_empty() && self.new.is_empty() && self.rest.is_empty()
    }

    pub fn len(&self) -> usize {
        self.due.len() + self.new.len() + self.rest.len()
    }
}

/// A study run over one or more documents' cards. It holds only card
/// references and reads their text from the documents live, so it writes
/// nothing to the documents and follows edits made while it runs.
///
/// It is a time-aware queue: a card you miss waits a minute, a new card
/// graded Hard waits ten minutes for its second sight, and a card graded
/// Good or Easy is done for the session. A waiting card
/// comes up once its time comes, before unseen ones. When only waiting cards
/// are left, the soonest shows at once rather than the run idling. Two
/// items of one card (its clozes) never come up back to back while anything
/// else is left.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Review {
    state: State,
    /// What each grade, skip, or drop replaced, newest last, for undo.
    history: Vec<State>,
    /// The time of the last call that gave one, in milliseconds. A card
    /// that vanishes is replaced as of then.
    clock: i64,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum State {
    Up(Session),
    Finished { total: u32, needed_again: u32 },
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Session {
    items: Vec<Item>,
    /// Unseen items, in the order they come up.
    fresh: Vec<usize>,
    /// The item showing. Its stage says which sight it is.
    current: usize,
    side: Side,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Item {
    card: CardRef,
    /// Had no schedule when the session started, so it takes the learning
    /// steps.
    new: bool,
    stage: Stage,
    /// Grades given to it this session.
    graded: u32,
    /// Graded Again at least once.
    again: bool,
    /// When a waiting item may come back, in milliseconds.
    due_at: i64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    Unseen,
    /// Missed: back after `AGAIN_STEP_MINUTES`.
    Missed,
    /// A new card graded Hard once: back after `LEARN_STEP_MINUTES`.
    Learning,
    Done,
    /// Skipped, suspended, or gone from its document.
    Dropped,
}

impl Item {
    fn waiting(&self) -> bool {
        matches!(self.stage, Stage::Missed | Stage::Learning)
    }

    fn counts(&self) -> bool {
        self.stage != Stage::Dropped
    }

    /// Where a grade takes it, as a spaced-repetition session does: Again
    /// brings it back, Hard on a new card shows it once more, and Good or
    /// Easy is done with it for today.
    fn after(&self, grade: Grade) -> Stage {
        match (grade, self.stage, self.new) {
            (Grade::Again, ..) => Stage::Missed,
            (Grade::Hard, Stage::Unseen | Stage::Missed, true) => Stage::Learning,
            _ => Stage::Done,
        }
    }
}

fn outcome(stage: Stage) -> Outcome {
    match stage {
        Stage::Missed => Outcome::Minutes(AGAIN_STEP_MINUTES),
        Stage::Learning => Outcome::Minutes(LEARN_STEP_MINUTES),
        _ => Outcome::Graduates,
    }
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
        /// Items seen so far, the one showing included.
        seen: u32,
        /// Items still to finish, the one showing included.
        left: u32,
        /// Items waiting to be seen again, besides the one showing.
        again: u32,
        /// Items in the run: those finished and those left.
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

    /// A review of `doc`'s cards shuffled by `seed`, each taken as a review
    /// card, or `None` when it has none.
    pub fn start(doc: &Document, seed: u64) -> Option<Review> {
        let items = Review::card_items(doc.space(), doc);
        Review::start_items(items, seed)
    }

    /// A review over an explicit list of card items (potentially spanning
    /// multiple notes), each taken as a review card with no learning steps,
    /// shuffled by `seed`, or `None` when empty.
    pub fn start_items(items: Vec<CardRef>, seed: u64) -> Option<Review> {
        Review::study(
            StudyItems {
                due: items,
                ..StudyItems::default()
            },
            seed,
            Timestamp::from_millis(0),
        )
    }

    /// A study session: due cards first, then new ones, then the rest, each
    /// part shuffled by `seed`. `None` when there are none.
    pub fn study(items: StudyItems, seed: u64, now: Timestamp) -> Option<Review> {
        let StudyItems {
            mut due,
            mut new,
            mut rest,
        } = items;
        shuffle(&mut due, seed);
        shuffle(&mut new, seed.rotate_left(17));
        shuffle(&mut rest, seed.rotate_left(34));
        let ordered = due
            .into_iter()
            .map(|card| (card, false))
            .chain(new.into_iter().map(|card| (card, true)))
            .chain(rest.into_iter().map(|card| (card, false)))
            .collect();
        Review::in_order(ordered, now)
    }

    /// A study session over every card in one order shuffled by `seed`,
    /// due, new and the rest mixed, and so the cards of several notes too:
    /// Study all. New cards still take the learning steps. `None` when
    /// there are none.
    pub fn study_mixed(items: StudyItems, seed: u64, now: Timestamp) -> Option<Review> {
        let StudyItems { due, new, rest } = items;
        let mut ordered: Vec<(CardRef, bool)> = due
            .into_iter()
            .map(|card| (card, false))
            .chain(new.into_iter().map(|card| (card, true)))
            .chain(rest.into_iter().map(|card| (card, false)))
            .collect();
        shuffle(&mut ordered, seed);
        Review::in_order(ordered, now)
    }

    /// A session over `ordered`, each card with whether it is new, in that
    /// order but for two clozes of one card back to back.
    fn in_order(ordered: Vec<(CardRef, bool)>, now: Timestamp) -> Option<Review> {
        let item = |card, new| Item {
            card,
            new,
            stage: Stage::Unseen,
            graded: 0,
            again: false,
            due_at: 0,
        };
        let items: Vec<Item> = ordered
            .into_iter()
            .map(|(card, new)| item(card, new))
            .collect();
        if items.is_empty() {
            return None;
        }
        let mut session = Session {
            fresh: (0..items.len()).collect(),
            items,
            current: 0,
            side: Side::Question,
        };
        session.fresh.retain(|&ix| ix != 0);
        // Two clozes of one card don't start back to back either.
        session.space_out_start();
        Some(Review {
            state: State::Up(session),
            history: Vec::new(),
            clock: now.as_millis(),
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
            State::Up(session) if session.side == Side::Question => {
                session.side = Side::Answer;
                true
            }
            _ => false,
        }
    }

    /// Grades the card showing in a single-document review.
    pub fn grade(&mut self, doc: &Document, grade: Grade, now: Timestamp) -> bool {
        self.grade_in(|space| (space == doc.space()).then_some(doc), grade, now)
            .is_some()
    }

    /// Grades the card showing in a multi-document review at `now`: Again
    /// brings it back after a minute, a new card graded Hard comes back once
    /// more after ten minutes, and Good or Easy is done for the session.
    /// Returns `Some(None)` if the showing card vanished and was skipped
    /// without grading, `Some(Some(graded))` if a card was graded, or `None`
    /// if nothing changed (e.g., on the question side or already finished).
    pub fn grade_in<'d>(
        &mut self,
        docs: impl Fn(SpaceId) -> Option<&'d Document>,
        grade: Grade,
        now: Timestamp,
    ) -> Option<Option<GradedCard>> {
        self.clock = now.as_millis();
        if self.settle_in(&docs) {
            return Some(None);
        }
        let before = self.state.clone();
        let State::Up(session) = &mut self.state else {
            return None;
        };
        if session.side != Side::Answer {
            return None;
        }
        let item = &mut session.items[session.current];
        let sight = match item.graded {
            0 => Sight::First,
            _ => Sight::Repeat { new: item.new },
        };
        item.stage = item.after(grade);
        item.graded += 1;
        item.again |= grade == Grade::Again;
        item.due_at = match item.stage {
            Stage::Missed => self.clock + i64::from(AGAIN_STEP_MINUTES) * MINUTE_MS,
            Stage::Learning => self.clock + i64::from(LEARN_STEP_MINUTES) * MINUTE_MS,
            _ => 0,
        };
        let card = item.card;
        self.history.push(before);
        self.next_in(&docs, Some(card.block));
        Some(Some(GradedCard { card, grade, sight }))
    }

    /// What each of `[Again, Hard, Good, Easy]` would do to the card
    /// showing, or `None` when none shows.
    pub fn outcomes(&self) -> Option<[Outcome; 4]> {
        let State::Up(session) = &self.state else {
            return None;
        };
        let item = &session.items[session.current];
        Some(Grade::ALL.map(|grade| outcome(item.after(grade))))
    }

    /// The sight a grade of the card showing would be, or `None` when none
    /// shows.
    pub fn sight(&self) -> Option<Sight> {
        let State::Up(session) = &self.state else {
            return None;
        };
        let item = &session.items[session.current];
        Some(match item.graded {
            0 => Sight::First,
            _ => Sight::Repeat { new: item.new },
        })
    }

    /// Takes the card showing out of this session, ungraded. Returns it, or
    /// `None` when none showed.
    pub fn skip_in<'d>(
        &mut self,
        docs: impl Fn(SpaceId) -> Option<&'d Document>,
        now: Timestamp,
    ) -> Option<CardRef> {
        self.clock = now.as_millis();
        if self.settle_in(&docs) {
            return None;
        }
        let before = self.state.clone();
        let State::Up(session) = &mut self.state else {
            return None;
        };
        let item = &mut session.items[session.current];
        item.stage = Stage::Dropped;
        let card = item.card;
        self.history.push(before);
        self.next_in(&docs, Some(card.block));
        Some(card)
    }

    /// Takes every item of `block` out of this session, as a suspend does.
    /// Returns whether any was in it.
    pub fn drop_block_in<'d>(
        &mut self,
        docs: impl Fn(SpaceId) -> Option<&'d Document>,
        block: BlockId,
        now: Timestamp,
    ) -> bool {
        self.clock = now.as_millis();
        let before = self.state.clone();
        let State::Up(session) = &mut self.state else {
            return false;
        };
        let mut any = false;
        for item in &mut session.items {
            if item.card.block == block && item.stage != Stage::Dropped && item.stage != Stage::Done
            {
                item.stage = Stage::Dropped;
                any = true;
            }
        }
        if !any {
            return false;
        }
        session
            .fresh
            .retain(|&ix| session.items[ix].stage != Stage::Dropped);
        let showing_dropped = session.items[session.current].stage == Stage::Dropped;
        self.history.push(before);
        if showing_dropped {
            self.next_in(&docs, Some(block));
        }
        true
    }

    /// Whether `undo` has a step to take back.
    pub fn can_undo(&self) -> bool {
        !self.history.is_empty()
    }

    /// Takes back the last grade, skip, or drop: the run is as it was right
    /// before it, with the same card showing its answer. Returns whether
    /// there was one.
    pub fn undo(&mut self) -> bool {
        match self.history.pop() {
            Some(state) => {
                self.state = state;
                true
            }
            None => false,
        }
    }

    /// What shows now in a single-document review.
    pub fn face<'d>(&mut self, doc: &'d Document) -> Face<'d> {
        self.face_in(|space| (space == doc.space()).then_some(doc))
    }

    /// What shows now in a multi-document review.
    pub fn face_in<'d>(&mut self, docs: impl Fn(SpaceId) -> Option<&'d Document>) -> Face<'d> {
        self.settle_in(&docs);
        match &self.state {
            State::Up(session) => {
                let card = session.items[session.current].card;
                let text = docs(card.space)
                    .and_then(|doc| doc.block(card.block))
                    .map_or("", Block::text);
                let parts = CardParts::of(text);
                let progress = session.progress();
                Face::Card {
                    side: session.side,
                    question: &text[range(parts.question)],
                    answer: parts.answer.map_or("", |answer| &text[range(answer)]),
                    seen: progress.seen,
                    left: progress.left,
                    again: progress.again,
                    total: progress.total,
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
        let State::Up(session) = &self.state else {
            return None;
        };
        let card = session.items[session.current].card;
        let doc = docs(card.space)?;
        let block = doc.block(card.block)?;
        Some((card, session.side, block, doc))
    }

    /// Drops the card showing when it is gone from its document or is no
    /// longer a matching card, and finishes when none is left. Returns
    /// whether the card showing changed, so a key meant for it does nothing
    /// to the next.
    fn settle_in<'d>(&mut self, docs: &impl Fn(SpaceId) -> Option<&'d Document>) -> bool {
        let State::Up(session) = &mut self.state else {
            return false;
        };
        let item = &mut session.items[session.current];
        if is_live_item(docs(item.card.space), item.card) {
            return false;
        }
        item.stage = Stage::Dropped;
        self.next_in(docs, None);
        true
    }

    /// Puts up the next card after the one showing left it, or finishes.
    /// A waiting card whose time has come goes first, then unseen ones,
    /// then the soonest waiting one. A card of `avoid`'s block goes last.
    fn next_in<'d>(
        &mut self,
        docs: &impl Fn(SpaceId) -> Option<&'d Document>,
        avoid: Option<BlockId>,
    ) {
        let clock = self.clock;
        let State::Up(session) = &mut self.state else {
            return;
        };
        session.side = Side::Question;
        loop {
            let mut waiting: Vec<usize> = (0..session.items.len())
                .filter(|&ix| session.items[ix].waiting())
                .collect();
            waiting.sort_by_key(|&ix| (session.items[ix].due_at, ix));
            let (ready, later): (Vec<usize>, Vec<usize>) = waiting
                .into_iter()
                .partition(|&ix| session.items[ix].due_at <= clock);
            let order: Vec<usize> = ready
                .into_iter()
                .chain(session.fresh.iter().copied())
                .chain(later)
                .collect();
            let pick = order
                .iter()
                .copied()
                .find(|&ix| Some(session.items[ix].card.block) != avoid)
                .or_else(|| order.first().copied());
            let Some(ix) = pick else {
                let total = session.items.iter().filter(|i| i.counts()).count() as u32;
                let needed_again = session
                    .items
                    .iter()
                    .filter(|i| i.counts() && i.again)
                    .count() as u32;
                self.state = State::Finished {
                    total,
                    needed_again,
                };
                return;
            };
            session.fresh.retain(|&fresh| fresh != ix);
            let item = &mut session.items[ix];
            if is_live_item(docs(item.card.space), item.card) {
                session.current = ix;
                return;
            }
            item.stage = Stage::Dropped;
        }
    }
}

struct Progress {
    seen: u32,
    left: u32,
    again: u32,
    total: u32,
}

impl Session {
    fn progress(&self) -> Progress {
        let counted = || self.items.iter().enumerate().filter(|(_, i)| i.counts());
        let total = counted().count() as u32;
        let done = counted().filter(|(_, i)| i.stage == Stage::Done).count() as u32;
        let seen = counted()
            .filter(|(ix, i)| i.graded > 0 || *ix == self.current)
            .count() as u32;
        let again = counted()
            .filter(|(ix, i)| i.waiting() && *ix != self.current)
            .count() as u32;
        Progress {
            seen,
            left: total - done,
            again,
            total,
        }
    }

    /// Orders the unseen items, the first included, so no two items of one
    /// card are back to back where that can be helped, keeping the shuffled
    /// order otherwise. Due, new, and other items stay in their parts.
    fn space_out_start(&mut self) {
        let order: Vec<usize> = std::iter::once(self.current)
            .chain(self.fresh.iter().copied())
            .collect();
        let mut spaced = Vec::with_capacity(order.len());
        let mut last = None;
        let mut start = 0;
        while start < order.len() {
            let kind = |ix: usize| (self.items[ix].new, self.items[ix].stage);
            let part = kind(order[start]);
            let end = (start..order.len())
                .find(|&k| kind(order[k]) != part)
                .unwrap_or(order.len());
            spaced.extend(spaced_out(&self.items, &order[start..end], &mut last));
            start = end;
        }
        self.current = spaced[0];
        self.fresh = spaced[1..].to_vec();
    }
}

/// `part` in its order, except that an item never follows one of its own
/// card's while another can go there: the first that differs from the one
/// before goes next, unless one card has more than half of what is left,
/// which then has to go wherever it can. `last` is the card before.
fn spaced_out(items: &[Item], part: &[usize], last: &mut Option<BlockId>) -> Vec<usize> {
    let block = |ix: usize| items[ix].card.block;
    let mut counts: HashMap<BlockId, usize> = HashMap::new();
    for &ix in part {
        *counts.entry(block(ix)).or_default() += 1;
    }
    let mut left: Vec<usize> = part.to_vec();
    let mut out = Vec::with_capacity(part.len());
    while !left.is_empty() {
        let n = left.len();
        let crowded = counts
            .iter()
            .filter(|(b, count)| **count > n / 2 && Some(**b) != *last)
            .map(|(b, _)| *b)
            .next();
        let pick = crowded
            .and_then(|b| left.iter().position(|&ix| block(ix) == b))
            .or_else(|| left.iter().position(|&ix| Some(block(ix)) != *last))
            .unwrap_or(0);
        let ix = left.remove(pick);
        let b = block(ix);
        if let Some(count) = counts.get_mut(&b) {
            *count -= 1;
        }
        *last = Some(b);
        out.push(ix);
    }
    out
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
