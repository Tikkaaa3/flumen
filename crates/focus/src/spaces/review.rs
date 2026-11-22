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
    BlockId, CardRef, CardSchedule, Document, Face, Grade, ImageHash, Layout, Page, Review, Side,
    SpaceId, format_interval,
};
use gpui::{
    AnyElement, App, Context, FocusHandle, KeyBinding, KeyDownEvent, RenderImage, Role,
    SharedString, Window, actions, div, prelude::*, px,
};
use image::Frame as ImageFrame;

use super::review_card::{ReviewImage, build_rich_card, render_segments, segments_spoken};
use super::tags::Control;
use super::{FocusNext, FocusPrev, SpacesPage, button, display_title};
use crate::clock::Clock;
use crate::images::Images;
use crate::keys;
use crate::loads;
use crate::motion;
use crate::replay::probe;
use crate::report::{FocusReport, ReviewProgress, ReviewShows, ReviewSnapshot};
use crate::shell::AppLibrary;
use crate::theme::Theme;

actions!(review, [CloseReview]);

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
    cx.bind_keys([KeyBinding::new("escape", CloseReview, Some(CONTEXT))]);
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
}

enum ReviewSessionState {
    Active {
        mode: ReviewMode,
        review: Review,
        total_in_scope: usize,
        /// Most conservative non-Again grade seen so far for a multi-cloze
        /// card block that still has other cloze items queued in this session.
        pending_block_grade: HashMap<BlockId, Grade>,
    },
    /// Calm empty state shown when a multi-note scope has no flashcards yet
    /// (so launching from Focus page always gives clear visual feedback).
    Empty { message: String },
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
        let seed = Clock::now(cx).as_millis() as u64;
        let today = Clock::today(cx);
        let library = self.library.read(cx);
        let Some(doc) = live_review_doc(library, space) else {
            self.close_review(window, cx);
            return;
        };
        let all = Review::card_items(space, doc);
        let total_in_scope = all.len();
        if total_in_scope == 0 {
            self.close_review(window, cx);
            return;
        }
        let (items, chosen_mode) = match mode {
            ReviewMode::All => (all, ReviewMode::All),
            ReviewMode::Due => {
                let due: Vec<CardRef> = all
                    .iter()
                    .copied()
                    .filter(|item| library.is_card_due(item.block, today))
                    .collect();
                if due.is_empty() {
                    (all, ReviewMode::All)
                } else {
                    (due, ReviewMode::Due)
                }
            }
        };
        let return_focus = self
            .reviewing
            .as_ref()
            .and_then(|r| r.return_focus.clone())
            .or_else(|| window.focused(cx));
        self.clear_review(window);
        match Review::start_items(items, seed) {
            Some(review) => {
                self.reviewing = Some(Reviewing {
                    scope: ReviewScope::Space(space),
                    state: ReviewSessionState::Active {
                        mode: chosen_mode,
                        review,
                        total_in_scope,
                        pending_block_grade: HashMap::new(),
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
        let seed = Clock::now(cx).as_millis() as u64;
        let today = Clock::today(cx);
        let (all, due, total_in_scope) = {
            let library = self.library.read(cx);
            let mut all = Vec::new();
            for &space in &spaces {
                if let Some(doc) = live_review_doc(library, space) {
                    all.extend(Review::card_items(space, doc));
                }
            }
            let total_in_scope = all.len();
            let due: Vec<CardRef> = all
                .iter()
                .copied()
                .filter(|item| library.is_card_due(item.block, today))
                .collect();
            (all, due, total_in_scope)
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
        let (items, chosen_mode) = match mode {
            ReviewMode::All => (all, ReviewMode::All),
            ReviewMode::Due => {
                if due.is_empty() {
                    (all, ReviewMode::All)
                } else {
                    (due, ReviewMode::Due)
                }
            }
        };
        self.clear_review(window);
        if let Some(review) = Review::start_items(items, seed) {
            self.reviewing = Some(Reviewing {
                scope: ReviewScope::Multi { title, spaces },
                state: ReviewSessionState::Active {
                    mode: chosen_mode,
                    review,
                    total_in_scope,
                    pending_block_grade: HashMap::new(),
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
        let today = Clock::today(cx);
        let outcome = {
            let Some(reviewing) = &mut self.reviewing else {
                return;
            };
            let ReviewSessionState::Active { review, .. } = &mut reviewing.state else {
                return;
            };
            let library = self.library.read(cx);
            review.grade_in(|space| live_review_doc(library, space), grade)
        };
        let Some(graded) = outcome else {
            return;
        };
        if let Some(reviewing) = &mut self.reviewing {
            reviewing.card_anim = motion::enabled().then(|| CardAnim::Next {
                started: Instant::now(),
            });
        }
        if let Some(graded) = graded {
            let persist_grade = if let Some(reviewing) = &mut self.reviewing
                && let ReviewSessionState::Active {
                    pending_block_grade,
                    ..
                } = &mut reviewing.state
            {
                if graded.grade == Grade::Again {
                    pending_block_grade.remove(&graded.card.block);
                    Some(Grade::Again)
                } else if graded.block_still_queued {
                    pending_block_grade
                        .entry(graded.card.block)
                        .and_modify(|prev| {
                            if graded.grade.index() < prev.index() {
                                *prev = graded.grade;
                            }
                        })
                        .or_insert(graded.grade);
                    None
                } else {
                    let combined = match pending_block_grade.remove(&graded.card.block) {
                        Some(prev) if prev.index() < graded.grade.index() => prev,
                        _ => graded.grade,
                    };
                    Some(combined)
                }
            } else {
                None
            };
            if let Some(final_grade) = persist_grade {
                self.library.update(cx, |library, cx| {
                    library.grade_card(graded.card.space, graded.card.block, final_grade, today);
                    cx.notify();
                });
            }
        }
        cx.notify();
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

    /// Counts `(total_items, due_items)` for `space` today.
    pub(super) fn note_card_counts(&self, space: SpaceId, cx: &App) -> (usize, usize) {
        let today = Clock::today(cx);
        let library = self.library.read(cx);
        let Some(doc) = live_review_doc(library, space) else {
            return (0, 0);
        };
        let items = Review::card_items(space, doc);
        let total = items.len();
        let due = items
            .iter()
            .filter(|item| library.is_card_due(item.block, today))
            .count();
        (total, due)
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
        let (total_items, due_items) = doc.map_or((0, 0), |doc| {
            let items = Review::card_items(space, doc);
            let due = items
                .iter()
                .filter(|item| library.is_card_due(item.block, today))
                .count();
            (items.len(), due)
        });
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
        let label = study_label(total_items, due_items);
        let handle = self.controls.handle(Control::Study, cx);
        let keys = div()
            .id("review")
            .when(!passive, |keys| keys.track_focus(&handle))
            .role(Role::Button)
            .aria_label(label.clone())
            .absolute()
            .size(px(1.))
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
                .child(if due_items > 0 {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child("Study")
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.muted)
                                .child(format!("{due_items} due")),
                        )
                        .into_any_element()
                } else {
                    div()
                        .text_color(theme.muted)
                        .child(label.clone())
                        .into_any_element()
                })
                .child(probe("space-review", usize::from(passive)))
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
                    pending_block_grade,
                } => {
                    let library = self.library.read(cx);
                    let mode = *mode;
                    let total_in_scope = *total_in_scope;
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
                            let source_title = scope.is_multi().then(|| {
                                library
                                    .space(card_ref.space)
                                    .map(display_title)
                                    .unwrap_or_else(|| "Untitled".into())
                            });
                            let mut intervals = CardSchedule::preview_intervals(
                                library.card_schedule(card_ref.block),
                                today,
                            );
                            // If an earlier cloze of this same block already parked a
                            // stricter grade (e.g. Hard), cap Good/Easy previews so the
                            // button hints match what FSRS will actually persist.
                            if let Some(&parked) = pending_block_grade.get(&card_ref.block) {
                                let cap = intervals[parked.index()];
                                for g in [Grade::Hard, Grade::Good, Grade::Easy] {
                                    if g.index() > parked.index() {
                                        intervals[g.index()] = intervals[g.index()].min(cap);
                                    }
                                }
                            }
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
                                    intervals,
                                    left,
                                    again,
                                    total,
                                    shown,
                                },
                                needed,
                            )
                        }
                        Face::Finished {
                            total,
                            needed_again,
                        } => (
                            scope,
                            OverlayBody::Finished {
                                total_in_scope,
                                total,
                                needed_again,
                            },
                            Vec::new(),
                        ),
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
                left,
                again,
                total,
                shown,
            } => {
                let can_study_all = mode == ReviewMode::Due && total_in_scope > total as usize;
                let el = card_face(
                    &scope,
                    side,
                    &rich,
                    source_title,
                    intervals,
                    left,
                    again,
                    can_study_all.then_some(total_in_scope),
                    transition,
                    &images,
                    theme,
                    cx,
                );
                (el, shown)
            }
            OverlayBody::Finished {
                total_in_scope,
                total,
                needed_again,
            } => {
                let done = done_text(total, needed_again);
                let el = end_face(&scope, done.clone(), total_in_scope, transition, theme, cx);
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
        intervals: [i32; 4],
        left: u32,
        again: u32,
        total: u32,
        shown: String,
    },
    Finished {
        total_in_scope: usize,
        total: u32,
        needed_again: u32,
    },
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

#[allow(clippy::too_many_arguments)]
fn card_face(
    scope: &ReviewScope,
    side: Side,
    rich: &super::review_card::RichCard,
    source_title: Option<SharedString>,
    intervals: [i32; 4],
    left: u32,
    again: u32,
    study_all_count: Option<usize>,
    transition: CardTransition,
    images: &HashMap<ImageHash, ReviewImage>,
    theme: &Theme,
    cx: &mut Context<SpacesPage>,
) -> AnyElement {
    let progress = if again > 0 {
        format!("{left} left, {again} needed Again")
    } else {
        format!("{left} left")
    };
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
        .relative()
        .when(card_offset_y.abs() > 0.01, |card| card.top(px(card_offset_y)))
        .when(card_opacity < 1., |card| card.opacity(card_opacity))
        .flex()
        .flex_col()
        .flex_shrink(1.)
        .min_h_0()
        .items_center()
        .gap(px(16.))
        .w_full()
        .max_w(px(CARD_WIDTH))
        .max_h(px(460.))
        .overflow_y_scroll()
        .p(px(32.))
        .rounded(px(10.))
        .border_1()
        .border_color(border_color)
        .bg(theme.surface)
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
        })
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
                let ivl = format_interval(intervals[grade.index()]);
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

    let study_all_btn = study_all_count.map(|total| {
        button("review-study-all", format!("Study all ({total})"), theme)
            .relative()
            .child(probe("review-study-all", 0))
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
                .child(div().flex_1().child(progress))
                .children(study_all_btn)
                .child(close_button(theme, cx)),
        )
        .child(card)
        .child(actions)
        .into_any_element()
}

fn done_text(total: u32, needed_again: u32) -> String {
    let cards = match total {
        1 => "1 card".to_owned(),
        n => format!("{n} cards"),
    };
    let again = match needed_again {
        0 => "none needed Again".to_owned(),
        n => format!("{n} needed Again"),
    };
    format!("Done. {cards}, {again}.")
}

fn end_face(
    scope: &ReviewScope,
    done: String,
    total_in_scope: usize,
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
                        .on_click(cx.listener(|page, _, window, cx| {
                            page.restart_review(ReviewMode::All, window, cx);
                        })),
                )
                .child(
                    button("review-export-tsv", "Export TSV\u{2026}", theme)
                        .relative()
                        .child(probe("review-export-tsv", 0))
                        .on_click(cx.listener(|page, _, window, cx| {
                            page.export_active_review_tsv(window, cx);
                        })),
                )
                .child(close_button(theme, cx)),
        )
        .into_any_element()
}

fn close_button(theme: &Theme, cx: &mut Context<SpacesPage>) -> impl IntoElement {
    button("review-close", "Close", theme)
        .relative()
        .child(probe("review-close", 0))
        .on_click(cx.listener(|page, _, window, cx| page.close_review(window, cx)))
}

/// The Study button's calm words for a note with `total` cards and `due` due.
fn study_label(total: usize, due: usize) -> String {
    if due > 0 {
        format!("Study \u{00b7} {due} due")
    } else {
        match total {
            1 => "Study all (1)".to_owned(),
            n => format!("Study all ({n})"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::study_label;

    #[test]
    fn the_study_button_shows_due_hint_or_study_all() {
        assert_eq!(study_label(5, 3), "Study \u{00b7} 3 due");
        assert_eq!(study_label(1, 1), "Study \u{00b7} 1 due");
        assert_eq!(study_label(10, 0), "Study all (10)");
        assert_eq!(study_label(1, 0), "Study all (1)");
    }
}
