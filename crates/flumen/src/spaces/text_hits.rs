//! The notes bar's "In notes" section: while the search holds a word of
//! two characters or more, the notes whose text holds every word, under
//! the notes listed by name and tag. The store looks on its own thread, so
//! typing never waits for it, and only the answer to the newest text shows.
//! The last answer stays until the next one comes, so the section doesn't
//! blink while a word is typed, or while it is asked again after the notes
//! changed. Each hit is two of the tree's rows, its
//! note's name and the excerpt, and a click or `Enter` opens the note with
//! the caret on the word, as `Ctrl+K` does.

use crate::i18n::tr;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use flumen_model::{NoteFilter, SpaceId};
use flumen_store::{HitAt, TextHit, query_words};
use gpui::{
    AnyElement, Context, FocusHandle, FontWeight, HighlightStyle, Role, SharedString, StyledText,
    Window, div, prelude::*, px,
};

use super::{Landing, SpacesPage, display_title, layout_icon};
use crate::replay::probe;
use crate::shell::AppLibrary;
use crate::theme::Theme;

/// The fewest characters the query's words need before its text is looked
/// in: one letter is in nearly every note.
const MIN_CHARS: usize = 2;
/// The most notes one search asks the store for.
const LIMIT: usize = 20;

/// The searches the bar sent for its text, and the answer it shows.
#[derive(Default)]
pub(super) struct TextSearch {
    asked: u64,
    /// The query the newest search was sent for, empty when none is out
    /// or shown.
    asked_for: String,
    /// How many batches the store had been sent when the newest search
    /// went out. A search queues behind every batch sent before it, so
    /// once more are sent the notes may have changed, and it is asked
    /// again.
    asked_at: u64,
    shown: Rc<[TextHit]>,
    /// The words of the query `shown` answers, which say where a hit lands.
    words: String,
    keys: HashMap<SpaceId, FocusHandle>,
    /// The hit row under the pointer: its note, and whether it is the
    /// name's row.
    hover: Option<(SpaceId, bool)>,
}

/// The section's rows, after the tree's.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum HitRow {
    /// The bar lists no note by name, which this line says.
    NoNames,
    /// "IN NOTES" and how many, and whether the store may have found more.
    Head(usize, bool),
    /// A hit's note, by its index in the hits.
    Name(usize),
    /// A hit's excerpt.
    Text(usize),
}

impl HitRow {
    /// The rows for `hits` hits, after a line that says no name matched
    /// when `no_names`. None when there is no hit.
    pub(super) fn rows(hits: usize, capped: bool, no_names: bool) -> Vec<HitRow> {
        if hits == 0 {
            return vec![];
        }
        let mut rows = Vec::with_capacity(hits * 2 + 2);
        if no_names {
            rows.push(HitRow::NoNames);
        }
        rows.push(HitRow::Head(hits, capped));
        for ix in 0..hits {
            rows.push(HitRow::Name(ix));
            rows.push(HitRow::Text(ix));
        }
        rows
    }
}

/// Whether `query`'s words are long enough to look for in the text.
fn wants_text(query: &str) -> bool {
    query_words(query)
        .chars()
        .filter(|c| !c.is_whitespace())
        .count()
        >= MIN_CHARS
}

impl SpacesPage {
    /// Sends a text search when the query changed, `listed` being the
    /// notes the bar shows by name, which the section leaves out. A query
    /// too short, or the Trash, clears the section at once.
    pub(super) fn sync_text_search(&mut self, listed: &[SpaceId], cx: &mut Context<Self>) {
        let query = match self.filter.trash {
            true => "",
            false => self.filter.query.trim(),
        };
        if !wants_text(query) {
            if !self.text.asked_for.is_empty() || !self.text.shown.is_empty() {
                self.text.asked += 1;
                self.text.asked_for.clear();
                self.text.shown = Rc::from([]);
                self.text.hover = None;
            }
            return;
        }
        let batches = self.store.batches_sent();
        if query == self.text.asked_for && batches == self.text.asked_at {
            return;
        }
        self.text.asked += 1;
        let seq = self.text.asked;
        self.text.asked_at = batches;
        query.clone_into(&mut self.text.asked_for);
        let words = query_words(query);
        let skip: HashSet<SpaceId> = listed.iter().copied().collect();
        let reply = self.store.search_text(query, LIMIT, skip);
        cx.spawn(async move |page, cx| {
            let hits = reply.await.unwrap_or_default();
            let _ = page.update(cx, |page, cx| {
                if page.text.asked != seq {
                    return;
                }
                page.text
                    .keys
                    .retain(|space, _| hits.iter().any(|hit| hit.space == *space));
                page.text.shown = hits.into();
                page.text.words = words;
                page.text.hover = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// The hits to draw: those of notes still active, not listed by name,
    /// and kept by the bar's other filters.
    pub(super) fn text_hits(&self, listed: &[SpaceId], library: &AppLibrary) -> Rc<[TextHit]> {
        if self.text.shown.is_empty() || self.text.asked_for.is_empty() {
            return Rc::from([]);
        }
        let listed: HashSet<SpaceId> = listed.iter().copied().collect();
        let others = NoteFilter {
            query: String::new(),
            sort: Default::default(),
            ..self.filter.clone()
        };
        let mut allowed: Option<HashSet<SpaceId>> = others
            .narrows()
            .then(|| library.notes(&others).into_iter().map(|s| s.id()).collect());
        if let Some(changed) = &self.changed_by_ai {
            let changed = changed.iter().copied();
            allowed = Some(match allowed {
                Some(ids) => changed.filter(|id| ids.contains(id)).collect(),
                None => changed.collect(),
            });
        }
        self.text
            .shown
            .iter()
            .filter(|hit| {
                !listed.contains(&hit.space)
                    && library
                        .space(hit.space)
                        .is_some_and(|space| space.is_active() && !space.is_inbox())
                    && allowed.as_ref().is_none_or(|ids| ids.contains(&hit.space))
            })
            .cloned()
            .collect()
    }

    /// Whether the store's last answer was cut at its limit, so more notes
    /// may hold the words.
    pub(super) fn text_capped(&self) -> bool {
        self.text.shown.len() >= LIMIT
    }

    /// Opens `hit`'s note where its words are.
    fn open_hit(&mut self, hit: &TextHit, window: &mut Window, cx: &mut Context<Self>) {
        let landing = match hit.at {
            HitAt::Block(block) => Landing::Match {
                block,
                query: self.text.words.clone(),
            },
            HitAt::Page(page) => Landing::Page(page),
            HitAt::Title => Landing::Open,
        };
        self.close_multi_review(window, cx);
        self.open_at(hit.space, landing, cx);
    }

    /// Opens the hit in `space`'s text, as `Enter` does on the lit one.
    /// Says whether it opened.
    pub(super) fn open_text_hit(
        &mut self,
        space: SpaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let library = self.library.read(cx);
        let listed = self.listed(library);
        let hits = self.text_hits(&listed, library);
        let hit = hits.iter().find(|hit| hit.space == space).cloned();
        let Some(hit) = hit else {
            return false;
        };
        self.open_hit(&hit, window, cx);
        true
    }

    /// Opens the first hit drawn, as `Enter` in the search does when no
    /// note's name matched. Says whether one opened.
    pub(super) fn open_first_hit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let library = self.library.read(cx);
        let listed = self.listed(library);
        let Some(hit) = self.text_hits(&listed, library).first().cloned() else {
            return false;
        };
        self.open_hit(&hit, window, cx);
        true
    }

    pub(super) fn hit_row(
        &mut self,
        row: HitRow,
        hits: &[TextHit],
        height: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match row {
            HitRow::NoNames => div()
                .h(px(height))
                .flex()
                .items_center()
                .px(px(12.))
                .text_size(px(crate::ui::TEXT_SM))
                .text_color(theme.ink_3)
                .child(self.empty_text(self.library.read(cx)))
                .into_any_element(),
            HitRow::Head(count, capped) => div()
                .h(px(height))
                .w_full()
                .flex()
                .items_end()
                .pb(px(5.))
                .px(px(12.))
                .child(
                    div()
                        .flex()
                        .w_full()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(crate::ui::TEXT_SM))
                        .font_weight(crate::ui::SEMIBOLD)
                        .text_color(theme.ink_2)
                        .child(probe("notes-hits", 0))
                        .child(tr("In notes"))
                        .child(
                            div()
                                .font_weight(crate::ui::MEDIUM)
                                .text_color(theme.ink_3)
                                .child(match capped {
                                    true => format!("{count}+"),
                                    false => count.to_string(),
                                }),
                        )
                        .child(div().flex_1().h(px(1.)).bg(theme.line)),
                )
                .into_any_element(),
            HitRow::Name(at) | HitRow::Text(at) => {
                let Some(hit) = hits.get(at).cloned() else {
                    return div().h(px(height)).into_any_element();
                };
                self.hit_half(at, hit, matches!(row, HitRow::Name(_)), height, theme, cx)
            }
        }
    }

    /// One of a hit's two rows: its note's name, which takes the keys, or
    /// its excerpt. The pointer over either lights both.
    fn hit_half(
        &mut self,
        at: usize,
        hit: TextHit,
        name: bool,
        height: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let space = hit.space;
        // While the search holds the keys its lit result is the one fill.
        let lit = match self.searching {
            true => self.lit_result() == Some(super::BarHit::Text(space)),
            false => self.text.hover.is_some_and(|(at, _)| at == space),
        };
        let library = self.library.read(cx);
        let (title, layout) = library
            .space(space)
            .map(|s| (display_title(s), s.layout()))
            .unwrap_or_else(|| (tr("Untitled").into(), flumen_model::Layout::Pages));
        let body = if name {
            let aside = match hit.at {
                HitAt::Page(page) => Some(format!("p. {}", page + 1)),
                _ => (hit.more > 0).then(|| format!("+{}", hit.more)),
            };
            div()
                .size_full()
                .flex()
                .items_end()
                .gap(px(6.))
                .pb(px(1.))
                .child(
                    div()
                        .flex_none()
                        .mb(px(1.))
                        .child(crate::editor::icons::icon(
                            layout_icon(layout),
                            crate::ui::ICON_SM,
                            theme.ink_3,
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(crate::ui::TEXT))
                        .font_weight(crate::ui::MEDIUM)
                        .text_color(theme.ink)
                        .child(title.clone()),
                )
                .children(aside.map(|aside| {
                    div()
                        .flex_none()
                        .text_size(px(crate::ui::TEXT_XS))
                        .text_color(theme.ink_3)
                        .child(aside)
                }))
        } else {
            let mut text = String::new();
            let mut matched = vec![];
            for run in hit.snippet.runs() {
                let start = text.len();
                text.push_str(run.text());
                if run.matched() {
                    matched.push(start..text.len());
                }
            }
            let strong = HighlightStyle {
                color: Some(theme.ink),
                font_weight: Some(FontWeight::SEMIBOLD),
                background_color: Some(theme.accent_soft),
                ..Default::default()
            };
            div().size_full().pl(px(20.)).pt(px(1.)).child(
                div()
                    .truncate()
                    .text_size(px(crate::ui::TEXT_SM))
                    .text_color(theme.ink_3)
                    .child(
                        StyledText::new(SharedString::from(text))
                            .with_highlights(matched.into_iter().map(|r| (r, strong))),
                    ),
            )
        };
        let id = SharedString::from(format!("notes-hit-{}-{}", space, u8::from(name)));
        let hover = theme.hover;
        let row = div()
            .id(id)
            .relative()
            .h(px(height))
            .mx(px(6.))
            .px(px(6.))
            .when(name, |row| row.rounded_t(px(crate::ui::R2)))
            .when(!name, |row| row.rounded_b(px(crate::ui::R2)))
            .when(lit, |row| row.bg(hover))
            .cursor_pointer()
            .child(probe(if name { "notes-hit" } else { "notes-hit-text" }, at))
            .child(body)
            .on_hover(cx.listener(move |page, hovered: &bool, _, cx| {
                // The other row of the hit may have taken the pointer first.
                let now = match *hovered {
                    true => Some((space, name)),
                    false => page.text.hover.filter(|lit| *lit != (space, name)),
                };
                if page.text.hover != now {
                    page.text.hover = now;
                    cx.notify();
                }
                if *hovered {
                    page.point_at_result(super::BarHit::Text(space), cx);
                }
            }))
            .on_click(cx.listener(move |page, _, window, cx| page.open_hit(&hit, window, cx)));
        if name {
            let keys = self
                .text
                .keys
                .entry(space)
                .or_insert_with(|| cx.focus_handle().tab_stop(true))
                .clone();
            crate::keys::tab_stop(
                row,
                Role::ListItem,
                trf!("{title}, in its text", title = title),
                theme,
            )
            .track_focus(&keys)
            .into_any_element()
        } else {
            row.into_any_element()
        }
    }
}
