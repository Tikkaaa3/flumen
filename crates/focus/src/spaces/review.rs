//! The review overlay over an open Space's editor, where its cards are
//! studied one at a time. It holds a `Review`, which reads the cards from
//! the document live and writes nothing.
//!
//! While it is open its own focus handle has the keys, so none of the
//! editor's bindings and no typing reach the document.

use focus_model::{Document, Face, Grade, Review, Side, SpaceId};
use gpui::{
    AnyElement, App, Context, KeyBinding, KeyDownEvent, Pixels, Role, SharedString, Window,
    actions, deferred, div, prelude::*, px,
};

use super::tags::Control;
use super::{FocusNext, FocusPrev, SpacesPage, button};
use crate::clock::Clock;
use crate::keys;
use crate::replay::probe;
use crate::report::{FocusReport, ReviewProgress, ReviewShows, ReviewSnapshot};
use crate::theme::Theme;

actions!(review, [CloseReview]);

const CONTEXT: &str = "Review";
const CARD_WIDTH: f32 = 560.;
/// How far the Study button sits from the note's top edge, and from its
/// right edge, which clears the undo and zoom column.
const STUDY_TOP: Pixels = px(8.);
const STUDY_RIGHT: f32 = 56.;

/// The Study button of a note that has cards. It shows over the note's top
/// right corner, so it floats above the document, while the keys meet it
/// where it has always been among the header's controls.
pub(super) struct StudyButton {
    /// In the header's order: the keys and a screen reader use this one.
    pub(super) keys: AnyElement,
    /// What shows and takes the pointer, except while a review covers it.
    pub(super) face: Option<AnyElement>,
}

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", CloseReview, Some(CONTEXT))]);
}

/// A review of one Space's cards, while its overlay is open.
pub(super) struct Reviewing {
    space: SpaceId,
    review: Review,
}

impl SpacesPage {
    /// Starts a review of `space`'s cards, shuffled by the clock, and gives
    /// it the keys. Nothing happens when the document holds no card.
    pub(super) fn start_review(
        &mut self,
        space: SpaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let seed = Clock::now(cx).as_millis() as u64;
        let review = self
            .library
            .read(cx)
            .document(space)
            .and_then(|doc| Review::start(doc, seed));
        match review {
            Some(review) => {
                self.reviewing = Some(Reviewing { space, review });
                window.focus(&self.review_focus, cx);
            }
            None => self.close_review(window, cx),
        }
        cx.notify();
    }

    /// Ends the review and gives the keys back to the editor.
    pub(super) fn close_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reviewing = None;
        if let Some(home) = self.keys_home(cx) {
            window.focus(&home, cx);
        }
        cx.notify();
    }

    /// `Space` flips, `Enter` advances, `1` is Again, and `2` is Got it. A
    /// key held down repeats, and a repeat does nothing, so a held `Enter`
    /// can't run through the deck. A key binding can't tell a repeat, so
    /// the review reads its keys here.
    fn review_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.modified() {
            return;
        }
        match (keystroke.key.as_str(), event.is_held) {
            ("space" | "enter" | "1" | "2", true) => {}
            ("space", false) => self.act(cx, Review::flip),
            ("enter", false) => self.advance(window, cx),
            ("1", false) => self.act(cx, |review, doc| review.grade(doc, Grade::Again)),
            ("2", false) => self.act(cx, |review, doc| review.grade(doc, Grade::GotIt)),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn act(&mut self, cx: &mut Context<Self>, verb: impl FnOnce(&mut Review, &Document) -> bool) {
        let Some(reviewing) = &mut self.reviewing else {
            return;
        };
        let library = self.library.read(cx);
        if let Some(doc) = library.document(reviewing.space)
            && verb(&mut reviewing.review, doc)
        {
            cx.notify();
        }
    }

    /// `Enter`: shows the answer, takes it as Got it, or starts again on
    /// the end screen.
    fn advance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reviewing) = &mut self.reviewing else {
            return;
        };
        let space = reviewing.space;
        let Some(doc) = self.library.read(cx).document(space) else {
            return;
        };
        let side = match reviewing.review.face(doc) {
            Face::Card { side, .. } => Some(side),
            Face::Finished { .. } => None,
        };
        match side {
            Some(Side::Question) => self.act(cx, Review::flip),
            Some(Side::Answer) => self.act(cx, |review, doc| review.grade(doc, Grade::GotIt)),
            None => self.start_review(space, window, cx),
        }
    }

    /// The Study button of the open note, which says how many cards a
    /// review takes, or `None` when the document holds none. `past` is how
    /// far from the note's right edge the panel beside it reaches. It also
    /// tells `--report-focus` what the overlay shows.
    pub(super) fn review_button(
        &mut self,
        space: SpaceId,
        title: String,
        past: f32,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<StudyButton> {
        let library = self.library.read(cx);
        let doc = library.document(space);
        let cards = doc.map_or(0, |doc| Review::cards(doc).count());
        let shows = match (&mut self.reviewing, doc) {
            (Some(reviewing), Some(doc)) => shows(reviewing.review.face(doc)),
            _ => ReviewShows::Closed,
        };
        FocusReport::observe_review(
            cx,
            ReviewSnapshot {
                space: title,
                cards,
                shows,
            },
        );
        if cards == 0 {
            return None;
        }
        let label = study_label(cards);
        let handle = self.controls.handle(Control::Study, cx);
        let keys = div()
            .id("review")
            .track_focus(&handle)
            .role(Role::Button)
            .aria_label(label.clone())
            .absolute()
            .size(px(1.))
            .on_click(cx.listener(move |page, _, window, cx| page.start_review(space, window, cx)))
            .into_any_element();
        let (hover, accent) = (theme.hover, theme.accent);
        let focused = handle.is_focused(window);
        let face = self.reviewing.is_none().then(|| {
            let shown = keys::keep_keys_on_click(div().id("review-face"))
                .relative()
                .px(px(10.))
                .py(px(4.))
                .rounded(px(6.))
                .border_1()
                .border_color(if focused { accent } else { theme.border })
                .bg(theme.surface)
                .shadow_sm()
                .text_size(px(12.))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(label)
                .child(probe("space-review", 0))
                .on_click(
                    cx.listener(move |page, _, window, cx| page.start_review(space, window, cx)),
                );
            deferred(
                div()
                    .absolute()
                    .top_full()
                    .mt(STUDY_TOP)
                    .right(px(STUDY_RIGHT.max(past)))
                    .child(shown),
            )
            .into_any_element()
        });
        Some(StudyButton { keys, face })
    }

    /// The overlay over the editor while a review is open.
    pub(super) fn review_overlay(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let reviewing = self.reviewing.as_mut()?;
        let library = self.library.read(cx);
        let doc = library.document(reviewing.space)?;
        let (body, shown) = match reviewing.review.face(doc) {
            Face::Card {
                side,
                question,
                answer,
                left,
                again,
                total: _,
            } => {
                let (question, answer) = (question.to_owned(), answer.to_owned());
                let shown = match side {
                    Side::Question => question.clone(),
                    Side::Answer => format!("{question}\nAnswer: {answer}"),
                };
                (
                    card_face(side, &question, &answer, left, again, theme, cx),
                    shown,
                )
            }
            Face::Finished {
                total,
                needed_again,
            } => {
                let done = done_text(total, needed_again);
                (end_face(done.clone(), theme, cx), done)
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
                // The keys stay here until the review closes.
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
                .p(px(24.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .child(body)
                .into_any_element(),
        )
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

fn card_face(
    side: Side,
    question: &str,
    answer: &str,
    left: u32,
    again: u32,
    theme: &Theme,
    cx: &mut Context<SpacesPage>,
) -> AnyElement {
    let progress = if again > 0 {
        format!("{left} left, {again} needed Again")
    } else {
        format!("{left} left")
    };
    let card = div()
        .id("review-card")
        .relative()
        .flex()
        .flex_col()
        .gap(px(16.))
        .w_full()
        .max_w(px(CARD_WIDTH))
        .p(px(32.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .child(probe("review-card", 0))
        .child(
            div()
                .text_size(px(22.))
                .line_height(px(30.))
                .text_center()
                .child(SharedString::from(question.to_owned())),
        )
        .when(side == Side::Answer, |card| {
            card.child(div().h(px(1.)).bg(theme.border)).child(
                div()
                    .flex()
                    .flex_col()
                    .text_size(px(18.))
                    .line_height(px(26.))
                    .text_center()
                    .children(answer.split('\n').map(|line| {
                        div()
                            .min_h(px(26.))
                            .child(SharedString::from(line.to_owned()))
                    })),
            )
        })
        .when(side == Side::Question, |card| {
            card.cursor_pointer()
                .on_click(cx.listener(|page, _, _, cx| page.act(cx, Review::flip)))
        });
    let actions = match side {
        Side::Question => div()
            .text_size(px(13.))
            .text_color(theme.muted)
            .child("Space to show the answer")
            .into_any_element(),
        Side::Answer => div()
            .flex()
            .gap(px(12.))
            .child(
                button("review-again", "Again", theme)
                    .relative()
                    .flex()
                    .gap(px(8.))
                    .child(div().text_color(theme.muted).child("1"))
                    .child(probe("review-again", 0))
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.act(cx, |review, doc| review.grade(doc, Grade::Again))
                    })),
            )
            .child(
                button("review-got-it", "Got it", theme)
                    .relative()
                    .flex()
                    .gap(px(8.))
                    .child(div().text_color(theme.muted).child("2"))
                    .child(probe("review-got-it", 0))
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.act(cx, |review, doc| review.grade(doc, Grade::GotIt))
                    })),
            )
            .into_any_element(),
    };
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(20.))
        .w_full()
        .child(
            div()
                .flex()
                .items_center()
                .w_full()
                .max_w(px(CARD_WIDTH))
                .text_size(px(13.))
                .text_color(theme.muted)
                .child(div().flex_1().child(progress))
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

fn end_face(done: String, theme: &Theme, cx: &mut Context<SpacesPage>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(20.))
        .child(div().text_size(px(22.)).child(done))
        .child(
            div()
                .flex()
                .gap(px(12.))
                .child(
                    button("review-restart", "Review again", theme)
                        .relative()
                        .child(probe("review-restart", 0))
                        .on_click(cx.listener(|page, _, window, cx| {
                            if let Some(space) = page.reviewing.as_ref().map(|r| r.space) {
                                page.start_review(space, window, cx);
                            }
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

/// The Study button's words for a review of `cards` cards.
fn study_label(cards: usize) -> String {
    match cards {
        1 => "Study 1 card".to_owned(),
        n => format!("Study {n} cards"),
    }
}

#[cfg(test)]
mod tests {
    use super::study_label;

    #[test]
    fn the_study_button_says_how_many_cards_it_studies() {
        assert_eq!(
            [1, 2, 10].map(study_label),
            ["Study 1 card", "Study 2 cards", "Study 10 cards"]
        );
    }
}
