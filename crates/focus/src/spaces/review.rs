//! The Study overlay for reviewing flashcards — either for a single open note,
//! across all notes matching `#tag` filters, or across notes linked to a Focus
//! session. Uses lightweight, zero-config FSRS scheduling stored per card block
//! in SQLite, renders rich cards (inline marks, cloze deletions, syntax-
//! highlighted code, and images), and keeps grading minimal and keyboard-first.
//!
//! While open, its own focus handle owns the keys so no editor bindings or
//! typing reach any document.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use focus_model::{
    Block, BlockId, CardRef, CardSchedule, Day, Document, Face, Grade, GradeStep, ImageHash,
    Layout, Outcome, Page, Review, Side, Sight, SpaceId, StudyItems, format_interval,
    format_minutes,
};
use gpui::{
    AnyElement, App, Context, FocusHandle, Hsla, KeyBinding, KeyDownEvent, RenderImage, Role,
    SharedString, Window, actions, div, prelude::*, px, relative,
};
use image::Frame as ImageFrame;

use super::review_card::{ReviewImage, build_rich_card, render_segments, segments_spoken};
use super::tags::Control;
use super::{FocusNext, FocusPrev, Landing, SpacesPage, button, display_title, text_button};
use crate::clock::Clock;
use crate::images::Images;
use crate::keys;
use crate::loads;
use crate::motion;
use crate::replay::probe;
use crate::report::{FocusReport, ReviewProgress, ReviewShows, ReviewSnapshot};
use crate::shell::AppLibrary;
use crate::theme::Theme;

actions!(review, [CloseReview, UndoGrade]);

const CONTEXT: &str = "Review";
const CARD_WIDTH: f32 = 580.;
const REVIEW_IMAGE_MAX_EDGE: u32 = 1284;

/// The Study button of a note that has cards: a chip in the pane's
/// top-right corner, beside the `...`, while the keys meet it among the
/// corner's controls.
pub(super) struct StudyButton {
    /// In the header's order: the keys and a screen reader use this one.
    pub(super) keys: AnyElement,
    /// What shows and takes the pointer, except while a review covers it.
    pub(super) face: Option<AnyElement>,
}

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", CloseReview, Some(CONTEXT)),
        KeyBinding::new("ctrl-z", UndoGrade, Some(CONTEXT)),
    ]);
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum ReviewScope {
    /// One open note (renders over that note's pane).
    Space(SpaceId),
    /// Multiple notes (`#tag` filter or Focus session linked notes; renders
    /// over the Shell content area).
    Multi { title: String, spaces: Vec<SpaceId> },
}

impl ReviewScope {
    fn is_multi(&self) -> bool {
        matches!(self, ReviewScope::Multi { .. })
    }

    fn single_space(&self) -> Option<SpaceId> {
        match self {
            ReviewScope::Space(id) => Some(*id),
            ReviewScope::Multi { .. } => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReviewMode {
    /// Only cards due today or never reviewed yet (falls back to all if 0 due
    /// when launched from Study).
    Due,
    /// Every card in the scope ("Study all").
    All,
    /// Due and new cards only, with no fall back: "Study due cards" across
    /// every note.
    DueOnly,
}

enum ReviewSessionState {
    Active {
        mode: ReviewMode,
        review: Review,
        total_in_scope: usize,
        /// What each step `Review::undo` can take back did outside the
        /// review, newest last, one per step.
        undo: Vec<StudyUndo>,
    },
    /// Calm empty state shown when a multi-note scope has no flashcards yet
    /// (so launching from Focus page always gives clear visual feedback).
    Empty { message: String },
}

/// What a step of a study session did outside the review itself, so undo
/// can put it back.
enum StudyUndo {
    /// A grade, and what it wrote, if it reached the card.
    Grade(Option<GradeStep>),
    Skip,
    /// A card suspended from Study.
    Suspend {
        space: SpaceId,
        block: BlockId,
    },
}

/// Active card transition in the Study overlay. Cleared as soon as it settles
/// so zero animation frames run while idle.
#[derive(Clone, Copy)]
enum CardAnim {
    /// 150 ms card flip matching `editor::card_face`.
    Flip { started: Instant },
    /// 120 ms subtle next-card entrance after grading or starting a session.
    Next { started: Instant },
}

/// Sampled frame state of a Study card transition.
#[derive(Clone, Copy)]
enum CardTransition {
    None,
    /// Normalized flip progress `0.0..1.0`.
    Flip(f32),
    /// Eased next-card progress `0.0..1.0`.
    Next(f32),
}

/// An active Study session, while its overlay is open.
pub(super) struct Reviewing {
    scope: ReviewScope,
    state: ReviewSessionState,
    /// Focus handle active right before this overlay opened, restored when a
    /// multi-note overlay closes.
    return_focus: Option<FocusHandle>,
    /// Decoded images cached for this Study session.
    images: HashMap<ImageHash, ReviewImage>,
    /// Current card flip or next-card transition, if any.
    card_anim: Option<CardAnim>,
}

impl Reviewing {
    pub(super) fn is_multi(&self) -> bool {
        self.scope.is_multi()
    }

    pub(super) fn single_space(&self) -> Option<SpaceId> {
        self.scope.single_space()
    }

    pub(super) fn take_ready_images(&mut self) -> Vec<Arc<RenderImage>> {
        self.images
            .drain()
            .filter_map(|(_, state)| match state {
                ReviewImage::Ready(image) => Some(image),
                _ => None,
            })
            .collect()
    }
}

/// Returns `space`'s loaded document only when the note is active and allowed
/// by any active restricted Focus session.
fn live_review_doc(library: &AppLibrary, space: SpaceId) -> Option<&Document> {
    library
        .space(space)
        .filter(|s| s.is_active() && s.layout() != Layout::Pdf && library.may_open(space))?;
    library.document(space)
}

/// The cards of `spaces` a session can take: every card item of each live
/// note that isn't suspended.
fn scope_items(library: &AppLibrary, spaces: &[SpaceId]) -> Vec<CardRef> {
    spaces
        .iter()
        .filter(|space| live_review_doc(library, **space).is_some())
        .flat_map(|space| library.studied_items(*space))
        .collect()
}

/// What a session in `mode` takes of `all` on `today`, and the mode it
/// runs in: Due falls back to every card when none is due or new.
fn session_items(
    library: &AppLibrary,
    all: Vec<CardRef>,
    mode: ReviewMode,
    today: Day,
) -> (StudyItems, ReviewMode) {
    match mode {
        ReviewMode::All => (library.study_items(all, today, true), ReviewMode::All),
        ReviewMode::Due | ReviewMode::DueOnly => {
            let items = library.study_items(all.iter().copied(), today, false);
            if items.is_empty() && mode == ReviewMode::Due {
                (library.study_items(all, today, true), ReviewMode::All)
            } else {
                (items, mode)
            }
        }
    }
}

/// How many of `cards` are due by tomorrow.
fn due_tomorrow(library: &AppLibrary, cards: &[CardRef], today: Day) -> usize {
    let tomorrow = today.plus(1);
    cards
        .iter()
        .filter(|card| {
            library
                .card_schedule(card.block, card.cloze)
                .is_some_and(|schedule| schedule.is_due(tomorrow))
        })
        .count()
}

/// The colour of the strip along the top of a card in Study.
fn card_strip_color(block: &Block, theme: &Theme) -> Hsla {
    // The edge a card has in its note, so it reads as the same card.
    crate::editor::card_edge(block.color(), theme)
}

impl SpacesPage {
    /// Drops any `RenderImage`s orphaned when a review closed outside a frame
    /// with a `Window` reference.
    pub(super) fn flush_orphan_review_images(&mut self, window: &mut Window) {
        for image in self.review_orphan_images.drain(..) {
            let _ = window.drop_image(image);
        }
    }

    /// Tears down any active review without a `Window`, queuing its GPU images
    /// to drop on the next frame and canceling in-flight multi-note loads.
    pub(super) fn discard_review(&mut self) {
        self.review_load_gen = self.review_load_gen.wrapping_add(1);
        if let Some(mut reviewing) = self.reviewing.take() {
            self.review_orphan_images
                .extend(reviewing.take_ready_images());
        }
    }

    /// Tears down any active review immediately with `window`, freeing GPU
    /// textures and canceling in-flight loads.
    pub(super) fn clear_review(&mut self, window: &mut Window) {
        self.review_load_gen = self.review_load_gen.wrapping_add(1);
        self.flush_orphan_review_images(window);
        if let Some(mut reviewing) = self.reviewing.take() {
            for image in reviewing.take_ready_images() {
                let _ = window.drop_image(image);
            }
        }
    }

    /// Closes an active multi-note Study overlay (called on Shell navigation,
    /// Settings toggle, tab switch, etc.).
    pub fn close_multi_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reviewing.as_ref().is_some_and(Reviewing::is_multi) {
            self.clear_review(window);
            cx.notify();
        }
    }

    /// Starts a review of `space`'s due cards (or all cards when none are due),
    /// shuffled by the clock, and gives it the keys.
    pub(super) fn start_review(
        &mut self,
        space: SpaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_review_mode(space, ReviewMode::Due, window, cx);
    }

    /// Starts a review of ALL cards in `space`, regardless of due schedule.
    pub(super) fn start_review_all(
        &mut self,
        space: SpaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_review_mode(space, ReviewMode::All, window, cx);
    }

    fn start_review_mode(
        &mut self,
        space: SpaceId,
        mode: ReviewMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.review_load_gen = self.review_load_gen.wrapping_add(1);
        let now = Clock::now(cx);
        let seed = now.as_millis() as u64;
        let today = Clock::today(cx);
        let library = self.library.read(cx);
        if live_review_doc(library, space).is_none() {
            self.close_review(window, cx);
            return;
        }
        let all = scope_items(library, &[space]);
        let total_in_scope = all.len();
        if total_in_scope == 0 {
            self.close_review(window, cx);
            return;
        }
        let (items, chosen_mode) = session_items(library, all, mode, today);
        let return_focus = self
            .reviewing
            .as_ref()
            .and_then(|r| r.return_focus.clone())
            .or_else(|| window.focused(cx));
        self.clear_review(window);
        match Review::study(items, seed, now) {
            Some(review) => {
                self.reviewing = Some(Reviewing {
                    scope: ReviewScope::Space(space),
                    state: ReviewSessionState::Active {
                        mode: chosen_mode,
                        review,
                        total_in_scope,
                        undo: Vec::new(),
                    },
                    return_focus,
                    images: HashMap::new(),
                    card_anim: motion::enabled().then(|| CardAnim::Next {
                        started: Instant::now(),
                    }),
                });
                window.focus(&self.review_focus, cx);
            }
            None => self.close_review(window, cx),
        }
        cx.notify();
    }

    /// Starts a multi-note Study session across `spaces` (e.g. a `#tag` filter
    /// or notes linked to a Focus session), loading any unloaded documents
    /// asynchronously first.
    pub fn start_multi_review(
        &mut self,
        title: String,
        spaces: Vec<SpaceId>,
        mode: ReviewMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.review_load_gen = self.review_load_gen.wrapping_add(1);
        let load_gen = self.review_load_gen;
        let return_focus = self
            .reviewing
            .as_ref()
            .and_then(|r| r.return_focus.clone())
            .or_else(|| window.focused(cx));
        let active_spaces: Vec<SpaceId> = {
            let library = self.library.read(cx);
            spaces
                .into_iter()
                .filter(|id| {
                    library.space(*id).is_some_and(|s| {
                        s.is_active() && s.layout() != Layout::Pdf && library.may_open(*id)
                    })
                })
                .collect()
        };
        if active_spaces.is_empty() {
            self.show_empty_multi_review(
                title.clone(),
                format!("No notes with flashcards in {title}."),
                return_focus,
                window,
                cx,
            );
            return;
        }
        let missing: Vec<SpaceId> = {
            let library = self.library.read(cx);
            active_spaces
                .iter()
                .copied()
                .filter(|id| library.needs_document(*id))
                .collect()
        };
        if missing.is_empty() {
            self.finish_start_multi_review(title, active_spaces, mode, return_focus, window, cx);
            return;
        }
        let store = self.store.clone();
        let library = self.library.clone();
        cx.spawn_in(window, async move |page, cx| {
            for id in missing {
                let load_task = match cx.update(|_, cx| loads::load(&store, &library, id, cx)) {
                    Ok(task) => task,
                    Err(_) => return,
                };
                let _ = load_task.await;
            }
            let _ = page.update_in(cx, |page, window, cx| {
                if page.review_load_gen == load_gen {
                    page.finish_start_multi_review(
                        title,
                        active_spaces,
                        mode,
                        return_focus,
                        window,
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    fn show_empty_multi_review(
        &mut self,
        title: String,
        message: String,
        return_focus: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_review(window);
        self.reviewing = Some(Reviewing {
            scope: ReviewScope::Multi {
                title,
                spaces: Vec::new(),
            },
            state: ReviewSessionState::Empty { message },
            return_focus,
            images: HashMap::new(),
            card_anim: motion::enabled().then(|| CardAnim::Next {
                started: Instant::now(),
            }),
        });
        window.focus(&self.review_focus, cx);
        cx.notify();
    }

    fn finish_start_multi_review(
        &mut self,
        title: String,
        spaces: Vec<SpaceId>,
        mode: ReviewMode,
        return_focus: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = Clock::now(cx);
        let seed = now.as_millis() as u64;
        let today = Clock::today(cx);
        let (items, chosen_mode, total_in_scope) = {
            let library = self.library.read(cx);
            let all = scope_items(library, &spaces);
            let total_in_scope = all.len();
            let (items, chosen_mode) = session_items(library, all, mode, today);
            (items, chosen_mode, total_in_scope)
        };
        if total_in_scope == 0 {
            self.show_empty_multi_review(
                title.clone(),
                format!("No flashcards in {title} yet."),
                return_focus,
                window,
                cx,
            );
            return;
        }
        if items.is_empty() {
            self.show_empty_multi_review(
                title,
                "Nothing to study today.".to_owned(),
                return_focus,
                window,
                cx,
            );
            return;
        }
        self.clear_review(window);
        if let Some(review) = Review::study(items, seed, now) {
            self.reviewing = Some(Reviewing {
                scope: ReviewScope::Multi { title, spaces },
                state: ReviewSessionState::Active {
                    mode: chosen_mode,
                    review,
                    total_in_scope,
                    undo: Vec::new(),
                },
                return_focus,
                images: HashMap::new(),
                card_anim: motion::enabled().then(|| CardAnim::Next {
                    started: Instant::now(),
                }),
            });
            window.focus(&self.review_focus, cx);
            cx.notify();
        }
    }

    /// Studies every due and new card in every note, as the notes bar's and
    /// the Focus page's Study due cards do. Trashed notes and PDFs are left
    /// out, as is any note a running session keeps closed.
    pub fn start_due_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let spaces: Vec<SpaceId> = self
            .library
            .read(cx)
            .active()
            .filter(|space| space.layout() != Layout::Pdf)
            .map(|space| space.id())
            .collect();
        self.start_multi_review(
            "Due cards".to_owned(),
            spaces,
            ReviewMode::DueOnly,
            window,
            cx,
        );
    }

    /// Restarts the active Study session in `mode` (e.g. "Study all").
    fn restart_review(&mut self, mode: ReviewMode, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scope) = self.reviewing.as_ref().map(|r| r.scope.clone()) else {
            return;
        };
        match scope {
            ReviewScope::Space(space) => self.start_review_mode(space, mode, window, cx),
            ReviewScope::Multi { title, spaces } => {
                self.start_multi_review(title, spaces, mode, window, cx)
            }
        }
    }

    /// Ends the review and restores focus cleanly to the editor or previous
    /// page control (never focusing an unmounted background editor).
    pub(super) fn close_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was_multi = self.reviewing.as_ref().is_some_and(Reviewing::is_multi);
        let return_focus = self
            .reviewing
            .as_mut()
            .and_then(|r| r.return_focus.take());
        self.clear_review(window);
        if was_multi {
            if let Some(target) = return_focus {
                window.focus(&target, cx);
            } else if self.library.read(cx).ui().page() == Page::Spaces
                && let Some(home) = self.keys_home(cx)
            {
                window.focus(&home, cx);
            } else {
                window.blur(cx);
            }
        } else if let Some(home) = self.keys_home(cx) {
            window.focus(&home, cx);
        }
        cx.notify();
    }

    /// `Space` flips, `Enter` advances (`Good` on answer, `Study all` on end,
    /// `Close` on empty), `1` Again, `2` Hard, `3` Good, `4` Easy. Key repeats
    /// are ignored so a held key can't race through the deck.
    fn review_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.modified() {
            return;
        }
        match (keystroke.key.as_str(), event.is_held) {
            ("space" | "enter" | "1" | "2" | "3" | "4", true) => {}
            ("space", false) => self.flip_review(cx),
            ("enter", false) => self.advance(window, cx),
            ("1", false) => self.grade_review(Grade::Again, cx),
            ("2", false) => self.grade_review(Grade::Hard, cx),
            ("3", false) => self.grade_review(Grade::Good, cx),
            ("4", false) => self.grade_review(Grade::Easy, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn flip_review(&mut self, cx: &mut Context<Self>) {
        let Some(reviewing) = &mut self.reviewing else {
            return;
        };
        let ReviewSessionState::Active { review, .. } = &mut reviewing.state else {
            return;
        };
        let library = self.library.read(cx);
        if review.flip_in(|space| live_review_doc(library, space)) {
            reviewing.card_anim = motion::enabled().then(|| CardAnim::Flip {
                started: Instant::now(),
            });
            cx.notify();
        }
    }

    fn grade_review(&mut self, grade: Grade, cx: &mut Context<Self>) {
        let (now, today) = (Clock::now(cx), Clock::today(cx));
        let outcome = {
            let Some(reviewing) = &mut self.reviewing else {
                return;
            };
            let ReviewSessionState::Active { review, .. } = &mut reviewing.state else {
                return;
            };
            let library = self.library.read(cx);
            review.grade_in(|space| live_review_doc(library, space), grade, now)
        };
        let Some(graded) = outcome else {
            return;
        };
        if let Some(graded) = graded {
            let step = self.library.update(cx, |library, cx| {
                let step = library.grade_card(graded.card, graded.grade, graded.sight, today);
                cx.notify();
                step
            });
            self.push_study_undo(StudyUndo::Grade(step));
        }
        self.next_card_anim();
        cx.notify();
    }

    fn push_study_undo(&mut self, step: StudyUndo) {
        if let Some(reviewing) = &mut self.reviewing
            && let ReviewSessionState::Active { undo, .. } = &mut reviewing.state
        {
            undo.push(step);
        }
    }

    fn next_card_anim(&mut self) {
        if let Some(reviewing) = &mut self.reviewing {
            reviewing.card_anim = motion::enabled().then(|| CardAnim::Next {
                started: Instant::now(),
            });
        }
    }

    /// `Ctrl+Z` or Undo: takes back the last grade, skip, or suspend, putting
    /// back the schedule it wrote. Each press goes one step further back.
    fn undo_review(&mut self, cx: &mut Context<Self>) {
        let step = {
            let Some(reviewing) = &mut self.reviewing else {
                return;
            };
            let ReviewSessionState::Active { review, undo, .. } = &mut reviewing.state else {
                return;
            };
            if !review.undo() {
                return;
            }
            undo.pop()
        };
        self.library.update(cx, |library, cx| {
            match step {
                Some(StudyUndo::Grade(Some(step))) => {
                    library.undo_grade(step);
                }
                Some(StudyUndo::Suspend { space, block }) => {
                    library.set_card_suspended(space, block, false);
                }
                Some(StudyUndo::Grade(None) | StudyUndo::Skip) | None => {}
            }
            cx.notify();
        });
        self.next_card_anim();
        cx.notify();
    }

    /// Skip: takes the card showing out of this session, ungraded.
    fn skip_review(&mut self, cx: &mut Context<Self>) {
        let now = Clock::now(cx);
        let skipped = {
            let Some(reviewing) = &mut self.reviewing else {
                return;
            };
            let ReviewSessionState::Active { review, .. } = &mut reviewing.state else {
                return;
            };
            let library = self.library.read(cx);
            review.skip_in(|space| live_review_doc(library, space), now)
        };
        if skipped.is_some() {
            self.push_study_undo(StudyUndo::Skip);
            self.next_card_anim();
        }
        cx.notify();
    }

    /// Suspend: the card showing, every cloze of it, stays out of Study
    /// until it is turned back on from the card.
    fn suspend_review(&mut self, cx: &mut Context<Self>) {
        let now = Clock::now(cx);
        let Some(card) = self.review_card(cx) else {
            return;
        };
        let suspended = self.library.update(cx, |library, cx| {
            let on = library.set_card_suspended(card.space, card.block, true);
            cx.notify();
            on
        });
        if !suspended {
            return;
        }
        let dropped = {
            let Some(reviewing) = &mut self.reviewing else {
                return;
            };
            let ReviewSessionState::Active { review, .. } = &mut reviewing.state else {
                return;
            };
            let library = self.library.read(cx);
            review.drop_block_in(|space| live_review_doc(library, space), card.block, now)
        };
        if dropped {
            self.push_study_undo(StudyUndo::Suspend {
                space: card.space,
                block: card.block,
            });
            self.next_card_anim();
        }
        cx.notify();
    }

    /// Edit: closes Study and opens the card's note with the caret in the
    /// card, to write in it.
    fn edit_review_card(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self.review_card(cx) else {
            return;
        };
        self.open_at(card.space, Landing::Card(card.block), cx);
    }

    /// The card showing, if one does.
    fn review_card(&mut self, cx: &mut Context<Self>) -> Option<CardRef> {
        let reviewing = self.reviewing.as_mut()?;
        let ReviewSessionState::Active { review, .. } = &mut reviewing.state else {
            return None;
        };
        let library = self.library.read(cx);
        review
            .current_in(|space| live_review_doc(library, space))
            .map(|(card, ..)| card)
    }

    /// `Enter`: shows the answer, grades it `Good`, starts `Study all` on the
    /// end screen, or closes an empty multi-note notice.
    fn advance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        enum Next {
            Flip,
            Good,
            RestartAll,
            Close,
        }
        let next = {
            let Some(reviewing) = &mut self.reviewing else {
                return;
            };
            match &mut reviewing.state {
                ReviewSessionState::Empty { .. } => Next::Close,
                ReviewSessionState::Active { review, .. } => {
                    let library = self.library.read(cx);
                    match review.face_in(|space| live_review_doc(library, space)) {
                        Face::Card {
                            side: Side::Question,
                            ..
                        } => Next::Flip,
                        Face::Card {
                            side: Side::Answer, ..
                        } => Next::Good,
                        Face::Finished { .. } => Next::RestartAll,
                    }
                }
            }
        };
        match next {
            Next::Flip => self.flip_review(cx),
            Next::Good => self.grade_review(Grade::Good, cx),
            Next::RestartAll => self.restart_review(ReviewMode::All, window, cx),
            Next::Close => self.close_review(window, cx),
        }
    }

    /// Starts decoding any card images not yet cached in `self.reviewing`.
    fn ensure_review_images(&mut self, hashes: &[ImageHash], cx: &mut Context<Self>) {
        let Some(reviewing) = &mut self.reviewing else {
            return;
        };
        let to_decode: Vec<ImageHash> = hashes
            .iter()
            .copied()
            .filter(|hash| !reviewing.images.contains_key(hash))
            .collect();
        if to_decode.is_empty() {
            return;
        }
        let Some(store) = cx.try_global::<Images>().map(|images| images.0.clone()) else {
            for hash in to_decode {
                reviewing.images.insert(hash, ReviewImage::Failed);
            }
            return;
        };
        for hash in to_decode {
            reviewing.images.insert(hash, ReviewImage::Decoding);
            let store = store.clone();
            let decoded = cx.background_executor().spawn(async move {
                store
                    .read(hash)
                    .ok()
                    .and_then(|bytes| crate::editor::decode_image(&bytes, REVIEW_IMAGE_MAX_EDGE).ok())
                    .map(|pixels| Arc::new(RenderImage::new(vec![ImageFrame::new(pixels)])))
            });
            cx.spawn(async move |page, cx| {
                let result = decoded.await;
                let _ = page.update(cx, |page, cx| {
                    if let Some(reviewing) = &mut page.reviewing
                        && matches!(reviewing.images.get(&hash), Some(ReviewImage::Decoding))
                    {
                        reviewing.images.insert(
                            hash,
                            match result {
                                Some(image) => ReviewImage::Ready(image),
                                None => ReviewImage::Failed,
                            },
                        );
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Counts `(total_items, to_study)` for `space` today: the cards that
    /// aren't suspended, and those due or new among them.
    pub(super) fn note_card_counts(&self, space: SpaceId, cx: &App) -> (usize, usize) {
        let today = Clock::today(cx);
        let library = self.library.read(cx);
        let all = scope_items(library, &[space]);
        let items = library.study_items(all.iter().copied(), today, false);
        (all.len(), items.len())
    }

    /// The Study button of the open note, showing a calm "N due" hint when
    /// cards are due and "Study all (N)" when caught up, or `None` when the
    /// document holds no card. Also tells `--report-focus` what the overlay
    /// shows.
    pub(super) fn review_button(
        &mut self,
        space: SpaceId,
        title: String,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<StudyButton> {
        let today = Clock::today(cx);
        let library = self.library.read(cx);
        let doc = live_review_doc(library, space);
        let cards = doc.map_or(0, |doc| Review::cards(doc).count());
        let all = scope_items(library, &[space]);
        let total_items = all.len();
        let study = library.study_items(all, today, false);
        let (due_items, new_items) = (study.due.len(), study.new.len());
        let shows = match (&mut self.reviewing, doc) {
            (Some(reviewing), Some(_)) if reviewing.scope == ReviewScope::Space(space) => {
                match &mut reviewing.state {
                    ReviewSessionState::Active { review, .. } => {
                        shows(review.face_in(|s| live_review_doc(library, s)))
                    }
                    ReviewSessionState::Empty { .. } => ReviewShows::Closed,
                }
            }
            _ => ReviewShows::Closed,
        };
        let passive = self.passive;
        if !passive {
            FocusReport::observe_review(
                cx,
                ReviewSnapshot {
                    space: title,
                    cards,
                    shows,
                },
            );
        }
        if total_items == 0 {
            return None;
        }
        let label = study_label(total_items, due_items, new_items);
        let handle = self.controls.handle(Control::Study, cx);
        let keys = div()
            .id("review")
            .when(!passive, |keys| keys.track_focus(&handle))
            .role(Role::Button)
            .aria_label(label.clone())
            .absolute()
            .size(px(1.))
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, window, cx| page.start_review(space, window, cx)))
            .into_any_element();
        let (hover, accent) = (theme.hover, theme.accent);
        let focused = handle.is_focused(window);
        let single_open = self
            .reviewing
            .as_ref()
            .is_some_and(|r| r.scope == ReviewScope::Space(space));
        let face = (passive || !single_open).then(|| {
            keys::keep_keys_on_click(div().id("review-face"))
                .relative()
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(28.))
                .px(px(10.))
                .rounded(px(8.))
                .border_1()
                .border_color(if focused { accent } else { theme.border })
                .bg(theme.raised)
                .text_size(px(12.5))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(if due_items + new_items > 0 {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child("Study")
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.muted)
                                .child(study_counts(due_items, new_items)),
                        )
                        .into_any_element()
                } else {
                    div()
                        .text_color(theme.muted)
                        .child(label.clone())
                        .into_any_element()
                })
                .child(probe("space-review", usize::from(passive)))
                .cursor_pointer()
                .on_click(
                    cx.listener(move |page, _, window, cx| page.start_review(space, window, cx)),
                )
                .into_any_element()
        });
        Some(StudyButton { keys, face })
    }

    /// The overlay over the open note's editor for single-note reviews.
    pub(super) fn review_overlay(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.flush_orphan_review_images(window);
        if self.reviewing.as_ref().is_none_or(Reviewing::is_multi) {
            return None;
        }
        self.render_review_overlay(theme, window, cx)
    }

    /// The overlay over the Shell content area for multi-note (`#tag` or Focus
    /// session) reviews.
    pub fn multi_review_overlay(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.flush_orphan_review_images(window);
        if self.reviewing.as_ref().is_none_or(|r| !r.is_multi()) {
            return None;
        }
        self.render_review_overlay(theme, window, cx)
    }

    fn render_review_overlay(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let today = Clock::today(cx);
        let transition = {
            let reviewing = self.reviewing.as_mut()?;
            match reviewing.card_anim {
                Some(CardAnim::Flip { started }) => {
                    if !motion::enabled() {
                        reviewing.card_anim = None;
                        CardTransition::None
                    } else {
                        let t = started.elapsed().as_secs_f32() / motion::CARD_FLIP.as_secs_f32();
                        if t >= 1. {
                            reviewing.card_anim = None;
                            CardTransition::None
                        } else {
                            window.request_animation_frame();
                            CardTransition::Flip(t)
                        }
                    }
                }
                Some(CardAnim::Next { started }) => {
                    if !motion::enabled() {
                        reviewing.card_anim = None;
                        CardTransition::None
                    } else {
                        let t = started.elapsed().as_secs_f32() / motion::CARD_NEXT.as_secs_f32();
                        if t >= 1. {
                            reviewing.card_anim = None;
                            CardTransition::None
                        } else {
                            window.request_animation_frame();
                            CardTransition::Next(motion::ease_out_cubic(t))
                        }
                    }
                }
                None => CardTransition::None,
            }
        };
        let (scope, body_data, needed_images) = {
            let reviewing = self.reviewing.as_mut()?;
            let scope = reviewing.scope.clone();
            match &mut reviewing.state {
                ReviewSessionState::Empty { message } => {
                    (scope, OverlayBody::Empty(message.clone()), Vec::new())
                }
                ReviewSessionState::Active {
                    mode,
                    review,
                    total_in_scope,
                    ..
                } => {
                    let library = self.library.read(cx);
                    let mode = *mode;
                    let total_in_scope = *total_in_scope;
                    let can_undo = review.can_undo();
                    let face = review.face_in(|s| live_review_doc(library, s));
                    match face {
                        Face::Card {
                            side,
                            seen,
                            left,
                            again,
                            total,
                            ..
                        } => {
                            let current = review.current_in(|s| live_review_doc(library, s))?;
                            let (card_ref, _, block, doc) = current;
                            let rich = build_rich_card(block, doc, card_ref.cloze, side);
                            let needed = rich.image_hashes.clone();
                            let source_title = scope.is_multi().then(|| {
                                library
                                    .space(card_ref.space)
                                    .map(display_title)
                                    .unwrap_or_else(|| "Untitled".into())
                            });
                            let intervals = grade_hints(
                                review.outcomes(),
                                review.sight(),
                                library.card_schedule(card_ref.block, card_ref.cloze),
                                card_ref,
                                today,
                            );
                            let strip = card_strip_color(block, theme);
                            let q_spoken = segments_spoken(&rich.question);
                            let shown = match side {
                                Side::Question => q_spoken,
                                Side::Answer => {
                                    let a_spoken = segments_spoken(&rich.answer);
                                    if a_spoken.is_empty() {
                                        q_spoken
                                    } else {
                                        format!("{q_spoken}\nAnswer: {a_spoken}")
                                    }
                                }
                            };
                            (
                                scope,
                                OverlayBody::Card {
                                    mode,
                                    total_in_scope,
                                    side,
                                    rich,
                                    source_title,
                                    intervals: Box::new(intervals),
                                    progress: Progress {
                                        seen,
                                        left,
                                        again,
                                        total,
                                    },
                                    can_undo,
                                    strip,
                                    shown,
                                },
                                needed,
                            )
                        }
                        Face::Finished { total, .. } => {
                            let spaces = match &scope {
                                ReviewScope::Space(space) => vec![*space],
                                ReviewScope::Multi { spaces, .. } => spaces.clone(),
                            };
                            let tomorrow =
                                due_tomorrow(library, &scope_items(library, &spaces), today);
                            (
                                scope,
                                OverlayBody::Finished {
                                    total_in_scope,
                                    total,
                                    tomorrow,
                                    can_undo,
                                },
                                Vec::new(),
                            )
                        }
                    }
                }
            }
        };

        if !needed_images.is_empty() {
            self.ensure_review_images(&needed_images, cx);
        }

        let images = self
            .reviewing
            .as_ref()
            .map(|r| r.images.clone())
            .unwrap_or_default();

        let (body, shown) = match body_data {
            OverlayBody::Empty(message) => (
                empty_face(&scope, message.clone(), transition, theme, cx),
                message,
            ),
            OverlayBody::Card {
                mode,
                total_in_scope,
                side,
                rich,
                source_title,
                intervals,
                progress,
                can_undo,
                strip,
                shown,
            } => {
                let can_study_all =
                    mode != ReviewMode::All && total_in_scope > progress.total as usize;
                let el = card_face(
                    CardView {
                        scope: &scope,
                        side,
                        rich: &rich,
                        source_title,
                        intervals: *intervals,
                        progress,
                        can_undo,
                        strip,
                        study_all_count: can_study_all.then_some(total_in_scope),
                        transition,
                        images: &images,
                    },
                    theme,
                    cx,
                );
                (el, shown)
            }
            OverlayBody::Finished {
                total_in_scope,
                total,
                tomorrow,
                can_undo,
            } => {
                let done = done_text(total, tomorrow);
                let el = end_face(
                    &scope,
                    done.clone(),
                    total_in_scope,
                    can_undo,
                    transition,
                    theme,
                    cx,
                );
                (el, done)
            }
        };

        Some(
            div()
                .id("review-overlay")
                .role(Role::Dialog)
                .aria_label("Review")
                .aria_description(shown)
                .track_focus(&self.review_focus)
                .key_context(CONTEXT)
                .on_key_down(cx.listener(Self::review_key))
                .on_action(
                    cx.listener(|page, _: &CloseReview, window, cx| page.close_review(window, cx)),
                )
                .on_action(cx.listener(|page, _: &UndoGrade, _, cx| page.undo_review(cx)))
                .on_action(|_: &FocusPrev, _, _| {})
                .on_action(|_: &FocusNext, _, _| {})
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|page, _, window, cx| window.focus(&page.review_focus, cx)),
                )
                .occlude()
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .min_h_0()
                .p(px(24.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .child(body)
                .into_any_element(),
        )
    }

    /// Exports all flashcards in the currently active Study scope as an
    /// Anki-compatible `.tsv` file.
    pub(super) fn export_active_review_tsv(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scope) = self.reviewing.as_ref().map(|r| r.scope.clone()) else {
            return;
        };
        match scope {
            ReviewScope::Space(space) => {
                self.start_export(
                    space,
                    super::export::ExportFormat::CardsTsv,
                    false,
                    window,
                    cx,
                );
            }
            ReviewScope::Multi { title, spaces } => {
                self.start_export_multi_cards_tsv(title, spaces, window, cx);
            }
        }
    }
}

enum OverlayBody {
    Empty(String),
    Card {
        mode: ReviewMode,
        total_in_scope: usize,
        side: Side,
        rich: super::review_card::RichCard,
        source_title: Option<SharedString>,
        intervals: Box<[String; 4]>,
        progress: Progress,
        can_undo: bool,
        strip: Hsla,
        shown: String,
    },
    Finished {
        total_in_scope: usize,
        total: u32,
        tomorrow: usize,
        can_undo: bool,
    },
}

/// Where a session is, as Study shows it.
#[derive(Clone, Copy)]
struct Progress {
    seen: u32,
    left: u32,
    again: u32,
    total: u32,
}

impl Progress {
    /// "12 of 100 · 4 to see again".
    fn text(self) -> String {
        let at = format!("{} of {}", self.seen, self.total);
        match self.again {
            0 => at,
            n => format!("{at} \u{00b7} {n} to see again"),
        }
    }

    /// How much of the session is done, `0.0..=1.0`.
    fn done(self) -> f32 {
        match self.total {
            0 => 0.,
            total => (total - self.left) as f32 / total as f32,
        }
    }
}

/// Each grade button's hint: the learning step it takes the card to, or
/// the days until it is due again.
fn grade_hints(
    outcomes: Option<[Outcome; 4]>,
    sight: Option<Sight>,
    stored: Option<&CardSchedule>,
    card: CardRef,
    today: Day,
) -> [String; 4] {
    let sight = sight.unwrap_or(Sight::First);
    Grade::ALL.map(|grade| match outcomes.map(|o| o[grade.index()]) {
        Some(Outcome::Minutes(minutes)) => format_minutes(minutes),
        Some(Outcome::Graduates) | None => {
            let key = (card.block, card.space, card.cloze);
            let next = CardSchedule::after_session_grade(stored, sight, grade, key, today);
            let due = next
                .as_ref()
                .or(stored)
                .map_or(1, |schedule| schedule.due_day.days() - today.days());
            format_interval(due.max(1))
        }
    })
}

fn shows(face: Face<'_>) -> ReviewShows {
    match face {
        Face::Card {
            side,
            question,
            left,
            again,
            total,
            ..
        } => {
            let progress = ReviewProgress {
                question: question.to_owned(),
                left,
                again,
                total,
            };
            match side {
                Side::Question => ReviewShows::Question(progress),
                Side::Answer => ReviewShows::Answer(progress),
            }
        }
        Face::Finished {
            total,
            needed_again,
        } => ReviewShows::Done {
            total,
            needed_again,
        },
    }
}

fn empty_face(
    scope: &ReviewScope,
    message: String,
    transition: CardTransition,
    theme: &Theme,
    cx: &mut Context<SpacesPage>,
) -> AnyElement {
    let subtitle = match scope {
        ReviewScope::Multi { title, .. } => Some(
            div()
                .text_size(px(13.))
                .text_color(theme.muted)
                .child(title.clone()),
        ),
        ReviewScope::Space(_) => None,
    };
    let (opacity, offset_y) = match transition {
        CardTransition::Next(e) => (0.15 + 0.85 * e, 10. * (1. - e)),
        _ => (1., 0.),
    };
    div()
        .relative()
        .when(offset_y.abs() > 0.01, |el| el.top(px(offset_y)))
        .when(opacity < 1., |el| el.opacity(opacity))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(16.))
        .children(subtitle)
        .child(div().text_size(px(18.)).child(message))
        .child(close_button(theme, cx))
        .into_any_element()
}

/// What the Study card shows.
struct CardView<'a> {
    scope: &'a ReviewScope,
    side: Side,
    rich: &'a super::review_card::RichCard,
    source_title: Option<SharedString>,
    intervals: [String; 4],
    progress: Progress,
    can_undo: bool,
    strip: Hsla,
    study_all_count: Option<usize>,
    transition: CardTransition,
    images: &'a HashMap<ImageHash, ReviewImage>,
}

fn card_face(view: CardView<'_>, theme: &Theme, cx: &mut Context<SpacesPage>) -> AnyElement {
    let CardView {
        scope,
        side,
        rich,
        source_title,
        intervals,
        progress,
        can_undo,
        strip,
        study_all_count,
        transition,
        images,
    } = view;
    let scope_badge = match scope {
        ReviewScope::Multi { title, .. } => Some(
            div()
                .px(px(8.))
                .py(px(2.))
                .rounded(px(6.))
                .bg(theme.selected)
                .text_size(px(12.))
                .text_color(theme.text)
                .child(title.clone()),
        ),
        ReviewScope::Space(_) => None,
    };

    let q_elements = render_segments("review-q-code", &rich.question, 22., 30., images, theme, cx);
    let a_elements = render_segments("review-a-code", &rich.answer, 18., 26., images, theme, cx);
    let has_answer_section = side == Side::Answer && !rich.answer.is_empty();

    // GPU-only card transitions (zero per-frame padding/height reflow):
    // - Flip (150 ms): card turns edge-on over the first 75 ms while hiding the
    //   incoming face (so cloze reveals never flash before edge-on), then opens
    //   and fades the revealed face + answer + grade actions in over 75..150 ms.
    // - Next (120 ms): subtle opacity + 10 px vertical settle.
    let (card_opacity, card_offset_y, content_alpha, border_color) = match transition {
        CardTransition::Flip(t) => {
            let open = motion::card_flip_scale(t);
            let reveal = motion::card_flip_text_alpha(t);
            let offset = if t < 0.5 {
                -8. * (1. - open)
            } else {
                8. * (1. - open)
            };
            let border = if side == Side::Answer {
                motion::lerp_hsla(theme.border, theme.accent.opacity(0.6), reveal)
            } else {
                theme.border
            };
            (0.25 + 0.75 * open, offset, reveal, border)
        }
        CardTransition::Next(e) => {
            let border = if side == Side::Answer {
                theme.accent.opacity(0.6)
            } else {
                theme.border
            };
            (0.15 + 0.85 * e, 10. * (1. - e), 1., border)
        }
        CardTransition::None => {
            let border = if side == Side::Answer {
                theme.accent.opacity(0.6)
            } else {
                theme.border
            };
            (1., 0., 1., border)
        }
    };

    let card = div()
        .id("review-card")
        .flex()
        .flex_col()
        .flex_shrink(1.)
        .min_h_0()
        .items_center()
        .gap(px(16.))
        .w_full()
        .overflow_y_scroll()
        .p(px(32.))
        .child(probe("review-card", 0))
        .when_some(source_title, |card, title| {
            card.child(
                div()
                    .flex_none()
                    .text_size(px(11.5))
                    .text_color(theme.faint)
                    .when(content_alpha < 1., |d| d.opacity(content_alpha))
                    .child(title),
            )
        })
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .w_full()
                .when(content_alpha < 1., |d| d.opacity(content_alpha))
                .children(q_elements),
        )
        .when(has_answer_section, |card| {
            card.child(
                div()
                    .flex_none()
                    .w_full()
                    .h(px(1.))
                    .bg(theme.border)
                    .when(content_alpha < 1., |d| d.opacity(content_alpha)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .w_full()
                    .when(content_alpha < 1., |d| d.opacity(content_alpha))
                    .children(a_elements),
            )
        });
    // Today's card with a 4 px strip along its top in the card's colour.
    let card = div()
        .id("review-card-frame")
        .relative()
        .when(card_offset_y.abs() > 0.01, |card| {
            card.top(px(card_offset_y))
        })
        .when(card_opacity < 1., |card| card.opacity(card_opacity))
        .flex()
        .flex_col()
        .flex_shrink(1.)
        .min_h_0()
        .w_full()
        .max_w(px(CARD_WIDTH))
        .max_h(px(460.))
        .overflow_hidden()
        .rounded(px(10.))
        .border_1()
        .border_color(border_color)
        .bg(theme.surface)
        .child(div().flex_none().w_full().h(px(4.)).bg(strip))
        .child(card)
        .when(side == Side::Question, |card| {
            card.cursor_pointer()
                .on_click(cx.listener(|page, _, _, cx| page.flip_review(cx)))
        });

    let actions = match side {
        Side::Question => div()
            .flex_none()
            .text_size(px(13.))
            .text_color(theme.muted)
            .child("Space to show the answer")
            .into_any_element(),
        Side::Answer => {
            let grade_btn = |id: &'static str,
                             probe_name: &'static str,
                             key_hint: &'static str,
                             grade: Grade,
                             primary: bool| {
                let ivl = intervals[grade.index()].clone();
                button(id, grade.label(), theme)
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .when(primary, |btn| btn.border_color(theme.accent))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.faint)
                            .child(ivl),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.muted)
                            .child(key_hint),
                    )
                    .child(probe(probe_name, 0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, _, cx| page.grade_review(grade, cx)))
            };
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .justify_center()
                .gap(px(10.))
                .when(content_alpha < 1., |row| row.opacity(content_alpha))
                .child(grade_btn(
                    "review-again",
                    "review-again",
                    "1",
                    Grade::Again,
                    false,
                ))
                .child(grade_btn(
                    "review-hard",
                    "review-hard",
                    "2",
                    Grade::Hard,
                    false,
                ))
                .child(grade_btn(
                    "review-got-it",
                    "review-got-it",
                    "3",
                    Grade::Good,
                    true,
                ))
                .child(grade_btn(
                    "review-easy",
                    "review-easy",
                    "4",
                    Grade::Easy,
                    false,
                ))
                .into_any_element()
        }
    };

    let tools = study_tools(can_undo, true, content_alpha, theme, cx);

    let study_all_btn = study_all_count.map(|total| {
        button("review-study-all", format!("Study all ({total})"), theme)
            .relative()
            .child(probe("review-study-all", 0))
            .cursor_pointer()
            .on_click(cx.listener(|page, _, window, cx| {
                page.restart_review(ReviewMode::All, window, cx);
            }))
    });

    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(20.))
        .w_full()
        .h_full()
        .min_h_0()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .w_full()
                .max_w(px(CARD_WIDTH))
                .text_size(px(13.))
                .text_color(theme.muted)
                .children(scope_badge)
                .child(div().flex_1().child(progress.text()))
                .children(study_all_btn)
                .child(close_button(theme, cx)),
        )
        .child(
            div()
                .id("review-progress")
                .flex_none()
                .w_full()
                .max_w(px(CARD_WIDTH))
                .h(px(3.))
                .mt(px(-14.))
                .rounded(px(2.))
                .bg(theme.border)
                .child(
                    div()
                        .h_full()
                        .w(relative(progress.done()))
                        .rounded(px(2.))
                        .bg(theme.accent),
                ),
        )
        .child(card)
        .child(actions)
        .child(tools)
        .into_any_element()
}

/// The small row under the grade buttons: Undo, Edit, Skip, and Suspend.
/// With no card showing, only Undo.
fn study_tools(
    can_undo: bool,
    card: bool,
    alpha: f32,
    theme: &Theme,
    cx: &mut Context<SpacesPage>,
) -> AnyElement {
    let dot = || {
        div()
            .text_size(px(12.))
            .text_color(theme.faint)
            .child("\u{00b7}")
    };
    let undo = text_button("review-undo", "\u{21b6} Undo".to_owned(), theme)
        .relative()
        .when(!can_undo, |b| b.opacity(0.45))
        .child(probe("review-undo", 0))
        .cursor_pointer()
        .on_click(cx.listener(|page, _, _, cx| page.undo_review(cx)));
    let mut row = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(2.))
        .when(alpha < 1., |row| row.opacity(alpha))
        .child(undo);
    if card {
        row = row
            .child(dot())
            .child(
                text_button("review-edit", "Edit".to_owned(), theme)
                    .relative()
                    .child(probe("review-edit", 0))
                    .cursor_pointer()
                    .on_click(cx.listener(|page, _, _, cx| page.edit_review_card(cx))),
            )
            .child(dot())
            .child(
                text_button("review-skip", "Skip".to_owned(), theme)
                    .relative()
                    .child(probe("review-skip", 0))
                    .cursor_pointer()
                    .on_click(cx.listener(|page, _, _, cx| page.skip_review(cx))),
            )
            .child(dot())
            .child(
                text_button("review-suspend", "Suspend".to_owned(), theme)
                    .relative()
                    .child(probe("review-suspend", 0))
                    .cursor_pointer()
                    .on_click(cx.listener(|page, _, _, cx| page.suspend_review(cx))),
            );
    }
    row.into_any_element()
}

/// "Done. 100 cards. 37 due tomorrow."
fn done_text(total: u32, tomorrow: usize) -> String {
    let cards = match total {
        1 => "1 card".to_owned(),
        n => format!("{n} cards"),
    };
    let due = match tomorrow {
        0 => "None due tomorrow".to_owned(),
        n => format!("{n} due tomorrow"),
    };
    format!("Done. {cards}. {due}.")
}

fn end_face(
    scope: &ReviewScope,
    done: String,
    total_in_scope: usize,
    can_undo: bool,
    transition: CardTransition,
    theme: &Theme,
    cx: &mut Context<SpacesPage>,
) -> AnyElement {
    let subtitle = match scope {
        ReviewScope::Multi { title, .. } => Some(
            div()
                .text_size(px(13.))
                .text_color(theme.muted)
                .child(title.clone()),
        ),
        ReviewScope::Space(_) => None,
    };
    let restart_label = if total_in_scope > 0 {
        format!("Study all ({total_in_scope})")
    } else {
        "Review again".to_owned()
    };
    let (opacity, offset_y) = match transition {
        CardTransition::Next(e) => (0.15 + 0.85 * e, 10. * (1. - e)),
        _ => (1., 0.),
    };
    div()
        .relative()
        .when(offset_y.abs() > 0.01, |el| el.top(px(offset_y)))
        .when(opacity < 1., |el| el.opacity(opacity))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(16.))
        .children(subtitle)
        .child(div().text_size(px(22.)).child(done))
        .child(
            div()
                .flex()
                .gap(px(10.))
                .child(
                    button("review-restart", restart_label, theme)
                        .relative()
                        .child(probe("review-restart", 0))
                        .cursor_pointer()
                        .on_click(cx.listener(|page, _, window, cx| {
                            page.restart_review(ReviewMode::All, window, cx);
                        })),
                )
                .child(
                    button("review-export-tsv", "Export TSV\u{2026}", theme)
                        .relative()
                        .child(probe("review-export-tsv", 0))
                        .cursor_pointer()
                        .on_click(cx.listener(|page, _, window, cx| {
                            page.export_active_review_tsv(window, cx);
                        })),
                )
                .child(close_button(theme, cx)),
        )
        .when(can_undo, |face| {
            face.child(study_tools(true, false, 1., theme, cx))
        })
        .into_any_element()
}

fn close_button(theme: &Theme, cx: &mut Context<SpacesPage>) -> impl IntoElement {
    button("review-close", "Close", theme)
        .relative()
        .child(probe("review-close", 0))
        .cursor_pointer()
        .on_click(cx.listener(|page, _, window, cx| page.close_review(window, cx)))
}

/// The Study button's calm words for a note with `total` cards, `due` of
/// them due and `new` never studied: "Study · 3 due · 5 new", or
/// "Study all (10)" when there is nothing to study.
fn study_label(total: usize, due: usize, new: usize) -> String {
    if due + new > 0 {
        format!("Study \u{00b7} {}", study_counts(due, new))
    } else {
        match total {
            1 => "Study all (1)".to_owned(),
            n => format!("Study all ({n})"),
        }
    }
}

/// "3 due · 5 new", leaving out a part that is none.
fn study_counts(due: usize, new: usize) -> String {
    match (due, new) {
        (0, new) => format!("{new} new"),
        (due, 0) => format!("{due} due"),
        (due, new) => format!("{due} due \u{00b7} {new} new"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Progress, done_text, study_label};

    #[test]
    fn the_study_button_shows_due_and_new_or_study_all() {
        assert_eq!(study_label(5, 3, 0), "Study \u{00b7} 3 due");
        assert_eq!(study_label(9, 3, 4), "Study \u{00b7} 3 due \u{00b7} 4 new");
        assert_eq!(study_label(4, 0, 4), "Study \u{00b7} 4 new");
        assert_eq!(study_label(10, 0, 0), "Study all (10)");
        assert_eq!(study_label(1, 0, 0), "Study all (1)");
    }

    #[test]
    fn progress_says_where_you_are_and_the_end_what_is_due_tomorrow() {
        let at = Progress {
            seen: 12,
            left: 90,
            again: 4,
            total: 100,
        };
        assert_eq!(at.text(), "12 of 100 \u{00b7} 4 to see again");
        assert!((at.done() - 0.1).abs() < 1e-6);
        let none = Progress { again: 0, ..at };
        assert_eq!(none.text(), "12 of 100");
        assert_eq!(done_text(100, 37), "Done. 100 cards. 37 due tomorrow.");
        assert_eq!(done_text(1, 0), "Done. 1 card. None due tomorrow.");
    }
}
