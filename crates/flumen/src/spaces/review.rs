//! The Study overlay for reviewing flashcards — either for a single open note,
//! across all notes matching `#tag` filters, or across notes linked to a Focus
//! session. Uses lightweight, zero-config FSRS scheduling stored per card block
//! in SQLite, renders rich cards (inline marks, cloze deletions, syntax-
//! highlighted code, and images), and keeps grading minimal and keyboard-first.
//!
//! While open, its own focus handle owns the keys so no editor bindings or
//! typing reach any document.

use crate::i18n::tr;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use flumen_model::{
    Block, BlockId, CardRef, CardSchedule, Day, Document, Face, Grade, GradeStep, ImageHash,
    Layout, Outcome, Page, Review, Side, Sight, SpaceId, StudyItems,
};
use gpui::{
    AnyElement, App, Context, FocusHandle, Hsla, KeyDownEvent, RenderImage, Role, SharedString,
    Window, actions, div, prelude::*, px, relative,
};
use image::Frame as ImageFrame;

use super::review_card::{ReviewImage, build_rich_card, render_segments, segments_spoken};
use super::tags::Control;
use super::{FocusNext, FocusPrev, Landing, SpacesPage, button, display_title, text_button};
use crate::clock::Clock;
use crate::editor::icons;
use crate::images::Images;
use crate::keys;
use crate::loads;
use crate::motion;
use crate::platform::KeyBinding;
use crate::replay::probe;
use crate::report::{FocusReport, ReviewProgress, ReviewShows, ReviewSnapshot};
use crate::shell::AppLibrary;
use crate::theme::Theme;

actions!(review, [CloseReview, UndoGrade]);

const CONTEXT: &str = "Review";
/// The Study card's width, as the design's review card.
const CARD_WIDTH: f32 = 600.;
/// The Study card's corner.
const CARD_CORNER: f32 = 16.;
const REVIEW_IMAGE_MAX_EDGE: u32 = 1284;

/// The Study button of a note that has cards: a chip in the pane's
/// top-right corner, beside the `...`, while the keys meet it among the
/// corner's controls.
pub(super) struct StudyButton {
    /// In the header's order: the keys and a screen reader use this one.
    pub(super) keys: AnyElement,
    /// What shows and takes the pointer, except while a review covers it.
    pub(super) face: Option<AnyElement>,
    /// With the Ribbon, the face without its word, which the Ribbon shows
    /// in place of `face` while its line is too narrow for the word. With
    /// the Ribbon both carry their own keys' stop.
    pub(super) bare: Option<AnyElement>,
    /// The count it shows.
    pub(super) number: gpui::SharedString,
}

pub(super) fn bind_keys(cx: &mut impl crate::keys::Bind) {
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

/// Starts a session: "Study all" mixes every card of the scope in a new
/// random order each time, across notes; the other modes keep due cards
/// first, then new ones.
fn study_in_mode(
    mode: ReviewMode,
    items: StudyItems,
    seed: u64,
    now: flumen_model::Timestamp,
) -> Option<Review> {
    match mode {
        ReviewMode::All => Review::study_mixed(items, seed, now),
        ReviewMode::Due | ReviewMode::DueOnly => Review::study(items, seed, now),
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

/// The colour of the strip along the top of a card in Study: the edge a
/// coloured card has in its note, so it reads as the same card. A card with
/// no colour shows none.
fn card_strip_color(block: &Block, theme: &Theme) -> Option<Hsla> {
    let color = block.color()?;
    Some(crate::editor::card_edge(Some(color), theme))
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

    /// Whether Study is open, over a note or over the window.
    pub fn studying(&self) -> bool {
        self.reviewing.is_some()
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
        match study_in_mode(chosen_mode, items, seed, now) {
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
                trf!("No notes with flashcards in {title}.", title = title),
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
                trf!("No flashcards in {title} yet.", title = title),
                return_focus,
                window,
                cx,
            );
            return;
        }
        if items.is_empty() {
            self.show_empty_multi_review(
                title,
                tr("Nothing to study today.").to_owned(),
                return_focus,
                window,
                cx,
            );
            return;
        }
        self.clear_review(window);
        if let Some(review) = study_in_mode(chosen_mode, items, seed, now) {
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
            tr("Due cards").to_owned(),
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
        let return_focus = self.reviewing.as_mut().and_then(|r| r.return_focus.take());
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
        // On one of its buttons they press it.
        let on_card = self.review_focus.is_focused(window);
        if !on_card && matches!(keystroke.key.as_str(), "space" | "enter") {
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
                    .and_then(|bytes| {
                        crate::editor::decode_image(&bytes, REVIEW_IMAGE_MAX_EDGE).ok()
                    })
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
        ribbon: bool,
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
        // A note with no cards has nothing to study, so it shows no Study.
        if cards == 0 && total_items == 0 {
            return None;
        }
        let label = match total_items {
            0 => tr("Study, no cards yet").to_owned(),
            _ => study_label(total_items, due_items, new_items),
        };
        let handle = self.controls.handle(Control::Study, cx);
        let keys_for = |cx: &mut Context<Self>| {
            div()
                .id("review")
                .when(!passive, |keys| keys.track_focus(&handle))
                .role(Role::Button)
                .aria_label(label.clone())
                .absolute()
                .size(px(1.))
                .cursor_pointer()
                .on_click(
                    cx.listener(move |page, _, window, cx| page.start_review(space, window, cx)),
                )
                .into_any_element()
        };
        let keys = keys_for(cx);
        let ring = theme.focus_ring();
        let focused = handle.is_focused(window);
        let compact = super::compact_bar(self.pane_width.get());
        let single_open = self
            .reviewing
            .as_ref()
            .is_some_and(|r| r.scope == ReviewScope::Space(space));
        // The stacked cards, "Study" and N, the accent's ink while any are
        // due or new: N is what is due or new today, else every card.
        let count = match due_items + new_items {
            0 => total_items,
            n => n,
        };
        let face = |compact: bool, cx: &mut Context<Self>| {
            crate::ui::count_frame(
                keys::keep_keys_on_click(div().id("review-face")),
                crate::editor::icons::menu::CARDS,
                tr("Study"),
                count.to_string(),
                due_items + new_items > 0,
                compact,
                ribbon,
                theme,
            )
            .when(focused, |face| face.shadow(ring.clone()))
            .tooltip(crate::key_sheet::tooltip(
                label.clone(),
                &[crate::key_sheet::PRESS],
            ))
            .child(probe("space-review", usize::from(passive)))
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, window, cx| page.start_review(space, window, cx)))
            .into_any_element()
        };
        let shows = passive || !single_open;
        // The Ribbon picks the form its line has room for, each with the
        // keys' own stop just before it, so the Tab walk keeps its order;
        // the page bar goes by the pane's width.
        let (face, bare) = match (shows, ribbon) {
            (false, _) => (None, None),
            (true, false) => (Some(face(compact, cx)), None),
            (true, true) => {
                let with_keys = |compact: bool, cx: &mut Context<Self>| {
                    div()
                        .relative()
                        .flex()
                        .flex_none()
                        .child(keys_for(cx))
                        .child(face(compact, cx))
                        .into_any_element()
                };
                (Some(with_keys(false, cx)), Some(with_keys(true, cx)))
            }
        };
        Some(StudyButton {
            keys,
            face,
            bare,
            number: count.to_string().into(),
        })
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
                    undo,
                } => {
                    let library = self.library.read(cx);
                    let mode = *mode;
                    let total_in_scope = *total_in_scope;
                    let can_undo = review.can_undo();
                    let face = review.face_in(|s| live_review_doc(library, s));
                    match face {
                        Face::Card {
                            side,
                            left,
                            again,
                            total,
                            ..
                        } => {
                            let current = review.current_in(|s| live_review_doc(library, s))?;
                            let (card_ref, _, block, doc) = current;
                            let rich = build_rich_card(block, doc, card_ref.cloze, side);
                            let needed = rich.image_hashes.clone();
                            let scope_title: SharedString = match &scope {
                                ReviewScope::Space(space) => library
                                    .space(*space)
                                    .map(display_title)
                                    .unwrap_or_else(|| tr("Untitled").into()),
                                ReviewScope::Multi { title, .. } => title.clone().into(),
                            };
                            let source_title = scope.is_multi().then(|| {
                                library
                                    .space(card_ref.space)
                                    .map(display_title)
                                    .unwrap_or_else(|| tr("Untitled").into())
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
                                        trf!(
                                            "{question}\nAnswer: {answer}",
                                            question = q_spoken,
                                            answer = a_spoken
                                        )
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
                                    scope_title,
                                    intervals: Box::new(intervals),
                                    progress: Progress { left, again, total },
                                    can_undo,
                                    strip,
                                    shown,
                                },
                                needed,
                            )
                        }
                        Face::Finished { total, .. } => {
                            let scope_title: SharedString = match &scope {
                                ReviewScope::Space(space) => library
                                    .space(*space)
                                    .map(display_title)
                                    .unwrap_or_else(|| tr("Untitled").into()),
                                ReviewScope::Multi { title, .. } => title.clone().into(),
                            };
                            // Skipped and suspended cards leave the count,
                            // yet the end names every card the session met.
                            let tally = Tally::of(undo);
                            let met = tally.graded + tally.skipped + tally.suspended;
                            (
                                scope,
                                OverlayBody::Finished {
                                    total: total.max(met as u32),
                                    tally,
                                    can_undo,
                                    scope_title,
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
                scope_title,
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
                        side,
                        rich: &rich,
                        source_title,
                        scope_title,
                        intervals: *intervals,
                        progress,
                        can_undo,
                        strip,
                        study_all_count: can_study_all.then_some(total_in_scope),
                        transition,
                        images: &images,
                        narrow: (1. ..NARROW_PANE).contains(&self.pane_width.get()),
                    },
                    theme,
                    cx,
                );
                (el, shown)
            }
            OverlayBody::Finished {
                total,
                tally,
                can_undo,
                scope_title,
            } => {
                let done = trf!("Review complete. {tally}", tally = tally.text());
                let el = end_face(
                    &scope,
                    EndView {
                        total,
                        tally,
                        can_undo,
                        scope_title,
                    },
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
                .aria_label(tr("Review"))
                .aria_description(shown)
                .track_focus(&self.review_focus)
                .key_context(CONTEXT)
                .on_key_down(cx.listener(Self::review_key))
                .on_action(
                    cx.listener(|page, _: &CloseReview, window, cx| page.close_review(window, cx)),
                )
                .on_action(cx.listener(|page, _: &UndoGrade, _, cx| page.undo_review(cx)))
                // `Tab` goes through the session's buttons and no further.
                .on_action(cx.listener(|page, _: &FocusPrev, window, cx| {
                    keys::walk_inside(&page.review_focus, false, window, cx)
                }))
                .on_action(cx.listener(|page, _: &FocusNext, window, cx| {
                    keys::walk_inside(&page.review_focus, true, window, cx)
                }))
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
                .px(relative(0.06))
                .bg(theme.scrim)
                .child(body)
                .into_any_element(),
        )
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
        scope_title: SharedString,
        intervals: Box<[String; 4]>,
        progress: Progress,
        can_undo: bool,
        strip: Option<Hsla>,
        shown: String,
    },
    Finished {
        total: u32,
        tally: Tally,
        can_undo: bool,
        scope_title: SharedString,
    },
}

/// What a finished session did: "Graded: 3 · Skipped: 0 · Suspended: 0",
/// labels before the numbers so no language has to make a word agree with
/// one.
#[derive(Clone, Copy, Default)]
struct Tally {
    graded: usize,
    skipped: usize,
    suspended: usize,
}

impl Tally {
    fn of(steps: &[StudyUndo]) -> Tally {
        steps.iter().fold(Tally::default(), |mut tally, step| {
            match step {
                StudyUndo::Grade(_) => tally.graded += 1,
                StudyUndo::Skip => tally.skipped += 1,
                StudyUndo::Suspend { .. } => tally.suspended += 1,
            }
            tally
        })
    }

    fn text(self) -> String {
        trf!(
            "Graded: {graded} \u{00b7} Skipped: {skipped} \u{00b7} Suspended: {suspended}",
            graded = self.graded,
            skipped = self.skipped,
            suspended = self.suspended
        )
    }
}

/// Where a session is, as Study shows it.
#[derive(Clone, Copy)]
struct Progress {
    left: u32,
    again: u32,
    total: u32,
}

impl Progress {
    /// "12 / 100 · 4 to see again": the cards finished, so the first card
    /// reads "0 / 3" and the end "3 / 3".
    fn text(self) -> String {
        let at = format!("{} / {}", self.total - self.left, self.total);
        match self.again {
            0 => at,
            n => trn!(
                "{at} \u{00b7} {count} to see again",
                "{at} \u{00b7} {count} to see again",
                n,
                at = at
            ),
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
        Some(Outcome::Minutes(minutes)) => trf!("{minutes} min", minutes = minutes),
        Some(Outcome::Graduates) | None => {
            let key = (card.block, card.space, card.cloze);
            let next = CardSchedule::after_session_grade(stored, sight, grade, key, today);
            let due = next
                .as_ref()
                .or(stored)
                .map_or(1, |schedule| schedule.due_day.days() - today.days());
            interval_hint(due.max(1))
        }
    })
}

/// The wait until a card is due again, short enough for a grade button:
/// 3d, 2w, 2mo, 1.5y.
fn interval_hint(days: i32) -> String {
    if days <= 0 {
        return tr("now").to_owned();
    }
    if days < 14 {
        return trf!("{count}d", count = days);
    }
    if days < 30 {
        return trf!("{count}w", count = (days + 3) / 7);
    }
    // To a tenth, without the tenth when it is a whole number.
    let tenths = |unit: f64| {
        let value = ((f64::from(days) / unit) * 10.0).round() / 10.0;
        if (value - value.round()).abs() < 0.05 {
            format!("{}", value.round() as i32)
        } else {
            format!("{value:.1}")
        }
    };
    if days < 365 {
        trf!("{count}mo", count = tenths(30.0))
    } else {
        trf!("{count}y", count = tenths(365.0))
    }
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
        ReviewScope::Multi { title, .. } => Some(title.clone()),
        ReviewScope::Space(_) => None,
    };
    let buttons = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .mt(px(10.))
        .child(close_button(theme, cx));
    study_stage(end_paper(subtitle, message, buttons, transition, theme))
}

/// The Study page: a column as wide as a card, centred in the pane, that
/// scrolls as a whole when the window is too short for it.
fn study_stage(column: impl IntoElement) -> AnyElement {
    div()
        .id("review-stage")
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .overflow_y_scroll()
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w_full()
                .max_w(px(CARD_WIDTH))
                .mx_auto()
                .my_auto()
                .pt(px(8.))
                .pb(px(30.))
                .child(column),
        )
        .into_any_element()
}

/// The end or empty face: a quiet paper with what happened and the buttons.
fn end_paper(
    subtitle: Option<String>,
    message: String,
    buttons: impl IntoElement,
    transition: CardTransition,
    theme: &Theme,
) -> impl IntoElement {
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
        .justify_center()
        .gap(px(8.))
        .w_full()
        .min_h(px(240.))
        .px(px(36.))
        .py(px(36.))
        .rounded(px(CARD_CORNER))
        .bg(theme.raised)
        .shadow(theme.shadow(3))
        .when_some(subtitle, |el, title| {
            el.child(
                div()
                    .text_size(px(crate::ui::TEXT))
                    .text_color(theme.ink_3)
                    .child(title),
            )
        })
        .child(
            div()
                .font_family(crate::ui::display_face())
                .text_size(px(crate::ui::TEXT_TITLE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.ink)
                .text_center()
                .child(message),
        )
        .child(buttons)
}

/// What the Study card shows.
struct CardView<'a> {
    side: Side,
    rich: &'a super::review_card::RichCard,
    source_title: Option<SharedString>,
    scope_title: SharedString,
    intervals: [String; 4],
    progress: Progress,
    can_undo: bool,
    strip: Option<Hsla>,
    study_all_count: Option<usize>,
    transition: CardTransition,
    images: &'a HashMap<ImageHash, ReviewImage>,
    narrow: bool,
}

/// Under this width the grade buttons hold their words and nothing beside
/// them, so their keys' numbers go.
const NARROW_PANE: f32 = 480.;

/// A grade's corner, as the design's grade keys.
const R_GRADE: f32 = 10.;

/// The four grades' colours: red, amber, green, and the accent.
fn grade_color(grade: Grade, theme: &Theme) -> Hsla {
    match grade {
        Grade::Again => theme.danger,
        Grade::Hard => theme.warn,
        Grade::Good => theme.ok,
        Grade::Easy => theme.accent,
    }
}

fn card_face(view: CardView<'_>, theme: &Theme, cx: &mut Context<SpacesPage>) -> AnyElement {
    let CardView {
        side,
        rich,
        source_title,
        scope_title,
        intervals,
        progress,
        can_undo,
        strip,
        study_all_count,
        transition,
        images,
        narrow,
    } = view;

    let q_elements = render_segments(
        "review-q-code",
        &rich.question,
        crate::ui::TEXT_TITLE,
        30.,
        images,
        theme,
        cx,
    );
    let a_elements = render_segments("review-a-code", &rich.answer, 16., 25., images, theme, cx);
    let has_answer_section = side == Side::Answer && !rich.answer.is_empty();

    // GPU-only card transitions (zero per-frame padding/height reflow):
    // - Flip (150 ms): card turns edge-on over the first 75 ms while hiding the
    //   incoming face (so cloze reveals never flash before edge-on), then opens
    //   and fades the revealed face + answer + grade actions in over 75..150 ms.
    // - Next (120 ms): subtle opacity + 10 px vertical settle.
    let (card_opacity, card_offset_y, content_alpha) = match transition {
        CardTransition::Flip(t) => {
            let open = motion::card_flip_scale(t);
            let reveal = motion::card_flip_text_alpha(t);
            let offset = if t < 0.5 {
                -8. * (1. - open)
            } else {
                8. * (1. - open)
            };
            (0.25 + 0.75 * open, offset, reveal)
        }
        CardTransition::Next(e) => (0.15 + 0.85 * e, 10. * (1. - e), 1.),
        CardTransition::None => (1., 0., 1.),
    };

    let content = div()
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .w_full()
        .my_auto()
        .when(content_alpha < 1., |d| d.opacity(content_alpha))
        .when_some(source_title, |card, title| {
            card.child(
                div()
                    .flex_none()
                    .mb(px(14.))
                    .text_size(px(crate::ui::TEXT_SM))
                    .text_color(theme.ink_3)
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
                .font_family(crate::ui::display_face())
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.ink)
                .children(q_elements),
        )
        .when(side == Side::Question, |card| {
            card.child(
                div()
                    .flex_none()
                    .mt(px(24.))
                    .text_size(px(crate::ui::TEXT))
                    .text_color(theme.ink_3)
                    .child(tr("Click or press Space to show answer")),
            )
        })
        .when(has_answer_section, |card| {
            card.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .w_full()
                    .mt(px(20.))
                    .pt(px(18.))
                    .border_t_1()
                    .border_dashed()
                    .border_color(theme.line_2)
                    .text_color(theme.ink_2)
                    .children(a_elements),
            )
        });
    // The card's sides, in the middle of the Study card: the question,
    // and after a flip the answer under a dashed line.
    let card = div()
        .id("review-card")
        .relative()
        .flex()
        .flex_col()
        .flex_none()
        .w_full()
        .min_h(px(200.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .w_full()
                .px(px(40.))
                .pt(px(40.))
                .pb(px(20.))
                .child(content),
        )
        .child(probe("review-card", 0))
        .when(side == Side::Question, |card| {
            card.cursor_pointer()
                .on_click(cx.listener(|page, _, _, cx| page.flip_review(cx)))
        });

    let actions = match side {
        Side::Question => keys::keep_keys_on_click(keys::tab_stop(
            div().id("study-show-answer"),
            Role::Button,
            tr("Show answer"),
            theme,
        ))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w_full()
        .h(px(crate::ui::H_XL))
        .mt(px(6.))
        .rounded(px(crate::ui::R3))
        .bg(theme.accent)
        .shadow(theme.primary_lift())
        .text_color(theme.on_accent)
        .text_size(px(crate::ui::TEXT_MD))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .hover(|s| s.opacity(0.92))
        .cursor_pointer()
        .child(tr("Show answer"))
        .on_click(cx.listener(|page, _, _, cx| page.flip_review(cx)))
        .into_any_element(),
        Side::Answer => {
            let lifted = theme.shadow(2);
            let grade_btn = |id: &'static str, key_hint: &'static str, grade: Grade| {
                let ivl = intervals[grade.index()].clone();
                let color = grade_color(grade, theme);
                let lifted = lifted.clone();
                // The design's grade: a raised key with the word over its
                // next interval, and a short bar in its colour at its foot.
                keys::keep_keys_on_click(keys::tab_stop(
                    div().id(id),
                    Role::Button,
                    tr(grade.label()),
                    theme,
                ))
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(1.))
                .h(px(52.))
                .rounded(px(R_GRADE))
                .bg(theme.raised)
                .shadow(theme.shadow(1))
                .text_color(theme.ink)
                .hover(move |s| s.shadow(lifted.clone()))
                .when(!narrow, |button| {
                    button.child(
                        div()
                            .absolute()
                            .top(px(5.))
                            .right(px(8.))
                            .text_size(px(crate::ui::TEXT_XS))
                            .text_color(theme.ink_3)
                            .child(key_hint),
                    )
                })
                .child(
                    div()
                        .text_size(px(crate::ui::TEXT))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(tr(grade.label())),
                )
                .child(
                    div()
                        .text_size(px(crate::ui::TEXT_XS))
                        .text_color(theme.ink_3)
                        .child(ivl),
                )
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left(px(12.))
                        .right(px(12.))
                        .h(px(2.))
                        .rounded_t(px(2.))
                        .bg(color),
                )
                .child(probe(id, 0))
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| page.grade_review(grade, cx)))
            };
            div()
                .flex()
                .flex_none()
                .w_full()
                .gap(px(8.))
                .mt(px(6.))
                .when(content_alpha < 1., |row| row.opacity(content_alpha))
                .child(grade_btn("review-again", "1", Grade::Again))
                .child(grade_btn("review-hard", "2", Grade::Hard))
                .child(grade_btn("review-got-it", "3", Grade::Good))
                .child(grade_btn("review-easy", "4", Grade::Easy))
                .into_any_element()
        }
    };

    let tools = study_tools(can_undo, true, content_alpha, theme, cx);

    let study_all_btn = study_all_count.map(|total| {
        text_button(
            "review-study-all",
            trf!("Study all ({count})", count = total),
            theme,
        )
        .relative()
        .child(probe("review-study-all", 0))
        .cursor_pointer()
        .on_click(cx.listener(|page, _, window, cx| {
            page.restart_review(ReviewMode::All, window, cx);
        }))
    });

    // The progress: a 3 px line in the accent on the well.
    let bar = div()
        .id("review-progress")
        .flex_1()
        .min_w(px(40.))
        .h(px(3.))
        .rounded(px(2.))
        .overflow_hidden()
        .bg(theme.well)
        .child(
            div()
                .h_full()
                .rounded(px(2.))
                .w(relative(progress.done()))
                .bg(theme.accent),
        );
    // "Study  Lisbon trip  3 / 12 ———————  ×": the card's head, small in
    // the third ink, with the progress beside the count.
    let top = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .w_full()
        .pt(px(10.))
        .pl(px(18.))
        .pr(px(10.))
        .text_size(px(crate::ui::TEXT_SM))
        .text_color(theme.ink_3)
        .child(icons::icon(icons::STUDY, crate::ui::ICON_SM, theme.ink_3))
        .child(
            div()
                .flex_none()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.ink_2)
                .child(tr("Study")),
        )
        .child(
            div()
                .min_w_0()
                .max_w(relative(0.36))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(scope_title),
        )
        .child(div().flex_none().child(progress.text()))
        .child(bar)
        .children(study_all_btn)
        .child(close_icon(theme, cx));

    // The design's review card: raised over the scrim with a 16 px corner
    // and the strongest shadow, a thin strip along its top in the card's
    // colour when it has one.
    study_stage(
        div()
            .relative()
            .when(card_offset_y.abs() > 0.01, |panel| {
                panel.top(px(card_offset_y))
            })
            .when(card_opacity < 1., |panel| panel.opacity(card_opacity))
            .flex()
            .flex_col()
            .w_full()
            .overflow_hidden()
            .rounded(px(CARD_CORNER))
            .bg(theme.raised)
            .shadow(theme.shadow(3))
            .when_some(strip, |panel, strip| {
                panel.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(px(3.))
                        .bg(strip),
                )
            })
            .child(top)
            .child(card)
            .child(div().flex_none().w_full().px(px(18.)).child(actions))
            .child(tools),
    )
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
    let (hover, ink) = (theme.hover, theme.ink);
    let tool = |id: &'static str, glyph: Option<icons::Glyph>, label: &'static str| {
        keys::keep_keys_on_click(keys::tab_stop(div().id(id), Role::Button, label, theme))
            .relative()
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(crate::ui::H))
            .px(px(8.))
            .rounded(px(crate::ui::R2))
            .text_size(px(crate::ui::TEXT_SM))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.ink_2)
            .hover(move |s| s.bg(hover).text_color(ink))
            .when_some(glyph, |el, glyph| {
                el.child(crate::ui::glyph(glyph, crate::ui::ICON_SM))
            })
            .child(label)
            .child(probe(id, 0))
            .cursor_pointer()
    };
    let undo = tool("review-undo", Some(icons::UNDO), tr("Undo"))
        .when(!can_undo, |b| b.opacity(0.45))
        .on_click(cx.listener(|page, _, _, cx| page.undo_review(cx)));
    let mut row = div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .pt(px(14.))
        .pb(px(14.))
        .when(alpha < 1., |row| row.opacity(alpha))
        .child(undo);
    if card {
        row = row
            .child(
                tool("review-edit", Some(icons::EDIT), tr("Edit"))
                    .on_click(cx.listener(|page, _, _, cx| page.edit_review_card(cx))),
            )
            .child(
                tool("review-skip", None, tr("Skip"))
                    .on_click(cx.listener(|page, _, _, cx| page.skip_review(cx))),
            )
            .child(
                tool("review-suspend", None, tr("Suspend"))
                    .on_click(cx.listener(|page, _, _, cx| page.suspend_review(cx))),
            );
    }
    row.into_any_element()
}

/// The end face, as the Study page draws it.
struct EndView {
    total: u32,
    tally: Tally,
    can_undo: bool,
    scope_title: SharedString,
}

/// "Review complete": the top line at "3 / 3" over a full bar, then a
/// card with what the session did, **Done**, **Undo** and **Review again**.
fn end_face(
    scope: &ReviewScope,
    view: EndView,
    transition: CardTransition,
    theme: &Theme,
    cx: &mut Context<SpacesPage>,
) -> AnyElement {
    let EndView {
        total,
        tally,
        can_undo,
        scope_title,
    } = view;
    let (opacity, offset_y) = match transition {
        CardTransition::Next(e) => (0.15 + 0.85 * e, 10. * (1. - e)),
        _ => (1., 0.),
    };
    let (hover, ink) = (theme.hover, theme.ink);
    let quiet = |id: &'static str, label: &'static str| {
        keys::keep_keys_on_click(keys::tab_stop(div().id(id), Role::Button, label, theme))
            .relative()
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(crate::ui::H_LG))
            .px(px(10.))
            .rounded(px(crate::ui::R3))
            .text_size(px(crate::ui::TEXT))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.ink_2)
            .hover(move |s| s.bg(hover).text_color(ink))
            .child(probe(id, 0))
            .cursor_pointer()
    };
    let undo = quiet("review-undo", tr("Undo"))
        .child(crate::ui::glyph(icons::UNDO, crate::ui::ICON))
        .child(tr("Undo"))
        .when(!can_undo, |b| b.opacity(0.45))
        .on_click(cx.listener(|page, _, _, cx| page.undo_review(cx)));
    let again = quiet("review-restart", tr("Review again"))
        .child(tr("Review again"))
        .on_click(cx.listener(|page, _, window, cx| {
            page.restart_review(ReviewMode::All, window, cx);
        }));
    let paper = div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .w_full()
        .min_h(px(280.))
        .px(px(46.))
        .pt(px(36.))
        .pb(px(28.))
        .child(
            div()
                .font_family(crate::ui::display_face())
                .text_size(px(crate::ui::TEXT_TITLE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.ink)
                .child(tr("Review complete")),
        )
        .child(
            div()
                .mt(px(14.))
                .mb(px(22.))
                .text_size(px(crate::ui::TEXT))
                .text_color(theme.ink_3)
                .child(tally.text()),
        )
        .child(close_button(theme, cx))
        .child(div().h(px(8.)))
        .child(undo)
        .child(div().h(px(8.)))
        .child(again)
        .children(multi_export(scope, theme, cx));
    let bar = div()
        .flex_1()
        .min_w(px(40.))
        .h(px(3.))
        .rounded(px(2.))
        .bg(theme.accent);
    let top = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .w_full()
        .pt(px(10.))
        .pl(px(18.))
        .pr(px(10.))
        .text_size(px(crate::ui::TEXT_SM))
        .text_color(theme.ink_3)
        .child(icons::icon(icons::STUDY, crate::ui::ICON_SM, theme.ink_3))
        .child(
            div()
                .flex_none()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.ink_2)
                .child(tr("Study")),
        )
        .child(
            div()
                .min_w_0()
                .max_w(relative(0.36))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(scope_title),
        )
        .child(div().flex_none().child(format!("{total} / {total}")))
        .child(bar)
        .child(close_icon(theme, cx));
    study_stage(
        div()
            .relative()
            .when(offset_y.abs() > 0.01, |el| el.top(px(offset_y)))
            .when(opacity < 1., |el| el.opacity(opacity))
            .flex()
            .flex_col()
            .w_full()
            .rounded(px(CARD_CORNER))
            .bg(theme.raised)
            .shadow(theme.shadow(3))
            .child(top)
            .child(paper),
    )
}

/// **Export TSV...** on the end of a Study over several notes, a tag's or
/// a session's: all its cards in one file. A Study over one note has none,
/// since the note's own **Export...** writes its cards.
fn multi_export(
    scope: &ReviewScope,
    theme: &Theme,
    cx: &mut Context<SpacesPage>,
) -> Option<impl IntoElement + use<>> {
    let ReviewScope::Multi { title, spaces } = scope else {
        return None;
    };
    let (title, spaces) = (title.clone(), spaces.clone());
    Some(
        button("review-export-tsv", tr("Export TSV\u{2026}"), theme)
            .relative()
            .child(probe("review-export-tsv", 0))
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, window, cx| {
                page.start_export_multi_cards_tsv(title.clone(), spaces.clone(), window, cx);
            })),
    )
}

/// **Done** on the end and empty faces: closes Study. Its element id is
/// its own: the x on the top line is `review-close` under the same parent,
/// and two elements with one id share one click state, so the frame drawn
/// between a press and its release left Done's release with no press and
/// the click did nothing. The replay probe keeps the name `review-close`.
fn close_button(theme: &Theme, cx: &mut Context<SpacesPage>) -> impl IntoElement {
    keys::keep_keys_on_click(keys::tab_stop(
        div().id("review-done"),
        Role::Button,
        tr("Done"),
        theme,
    ))
    .relative()
    .flex()
    .items_center()
    .h(px(crate::ui::H_LG))
    .px(px(18.))
    .rounded(px(crate::ui::R3))
    .bg(theme.accent)
    .shadow(theme.primary_lift())
    .text_color(theme.on_accent)
    .text_size(px(crate::ui::TEXT))
    .font_weight(gpui::FontWeight::SEMIBOLD)
    .hover(|s| s.opacity(0.92))
    .child(tr("Done"))
    .child(probe("review-close", 0))
    .child(probe("review-done", 0))
    .cursor_pointer()
    .on_click(cx.listener(|page, _, window, cx| page.close_review(window, cx)))
}

/// The × at the end of Study's top line: ends the review.
fn close_icon(theme: &Theme, cx: &mut Context<SpacesPage>) -> impl IntoElement {
    let (hover, ink) = (theme.hover, theme.ink);
    keys::keep_keys_on_click(keys::tab_stop(
        div().id("review-close"),
        Role::Button,
        tr("End review"),
        theme,
    ))
    .relative()
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .size(px(crate::ui::H))
    .rounded(px(crate::ui::R2))
    .text_color(theme.ink_3)
    .hover(move |s| s.bg(hover).text_color(ink))
    .child(crate::ui::glyph(icons::CLOSE, crate::ui::ICON))
    .child(probe("review-close", 0))
    .cursor_pointer()
    .on_click(cx.listener(|page, _, window, cx| page.close_review(window, cx)))
}

/// The Study button's calm words for a note with `total` cards, `due` of
/// them due and `new` never studied: "Study · 3 due · 5 new", or
/// "Study all (10)" when there is nothing to study.
fn study_label(total: usize, due: usize, new: usize) -> String {
    if due + new > 0 {
        trf!("Study \u{00b7} {counts}", counts = study_counts(due, new))
    } else {
        trf!("Study all ({count})", count = total)
    }
}

/// "3 due · 5 new", leaving out a part that is none.
fn study_counts(due: usize, new: usize) -> String {
    match (due, new) {
        (0, new) => trn!("{count} new", "{count} new", new),
        (due, 0) => trn!("{count} due", "{count} due", due),
        (due, new) => trf!(
            "{due} \u{00b7} {new}",
            due = trn!("{count} due", "{count} due", due),
            new = trn!("{count} new", "{count} new", new)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{Progress, StudyUndo, Tally, study_label};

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
            left: 90,
            again: 4,
            total: 100,
        };
        assert_eq!(at.text(), "10 / 100 \u{00b7} 4 to see again");
        assert!((at.done() - 0.1).abs() < 1e-6);
        let none = Progress { again: 0, ..at };
        assert_eq!(none.text(), "10 / 100");
        let first = Progress {
            left: 3,
            again: 0,
            total: 3,
        };
        assert_eq!(first.text(), "0 / 3");
        let steps = [
            StudyUndo::Grade(None),
            StudyUndo::Grade(None),
            StudyUndo::Skip,
        ];
        assert_eq!(
            Tally::of(&steps).text(),
            "Graded: 2 \u{00b7} Skipped: 1 \u{00b7} Suspended: 0"
        );
    }
}
