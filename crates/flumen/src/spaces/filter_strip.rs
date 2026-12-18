//! The hint line under the notes bar's top row that says what narrows
//! the list, with one x to clear it, and the live tag counts the filter
//! panel shows.

use crate::i18n::{tr, trc};
use std::collections::{BTreeSet, HashMap};

use flumen_model::{Layout, NoteFilter, Space, TagColor, TagId, TagMatch};
use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};

use super::SpacesPage;
use crate::replay::probe;
use crate::shell::AppLibrary;
use crate::theme::Theme;

/// Live per-tag counts under the current filter (excluding picked tags under OR,
/// or intersecting with picked tags under AND).
pub(super) fn live_tag_counts(
    library: &AppLibrary,
    filter: &NoteFilter,
    changed_by_ai: Option<&std::collections::HashSet<flumen_model::SpaceId>>,
) -> (Vec<flumen_model::SpaceId>, HashMap<TagId, usize>) {
    let base_filter = NoteFilter {
        tags: BTreeSet::new(),
        ..filter.clone()
    };
    // **Changed by AI** narrows the list, so it narrows the counts too.
    let kept = |space: &&Space| changed_by_ai.is_none_or(|ids| ids.contains(&space.id()));
    let base: Vec<&Space> = library
        .notes(&base_filter)
        .into_iter()
        .filter(kept)
        .collect();
    let matched: Vec<&Space> = library.notes(filter).into_iter().filter(kept).collect();
    let source: &[&Space] = match filter.tag_match {
        TagMatch::All => &matched,
        TagMatch::Any => &base,
    };
    let mut counts: HashMap<TagId, usize> = HashMap::new();
    for space in source {
        for &tag in space.tags() {
            *counts.entry(tag).or_insert(0) += 1;
        }
    }
    let matched_ids = matched.into_iter().map(Space::id).collect();
    (matched_ids, counts)
}

impl SpacesPage {
    /// The design's hint line over a searched or filtered list: what
    /// narrows it, as its kind (or All) and its picked tags, and an x that
    /// clears the search and every filter. Starred and the Trash name
    /// themselves already, so they show it only with tags picked.
    pub(super) fn active_filter_strip(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tags: Vec<TagId> = self.filter.tags.iter().copied().collect();
        let narrowed = !self.filter.query.is_empty()
            || self.filter.kind.is_some()
            || self.filter.scratch
            || self.filter.favorites
            || self.filter.trash
            || self.changed_by_ai.is_some()
            || !tags.is_empty();
        let named = self.filter.favorites || self.filter.trash || self.ai_only();
        if !narrowed || (named && tags.is_empty()) {
            return None;
        }
        let mut what: Vec<String> = Vec::new();
        if let Some(kind) = self.filter.kind {
            what.push(
                match kind {
                    Layout::Pages => tr("Pages"),
                    Layout::Canvas => tr("Spaces"),
                    Layout::Pdf => tr("PDFs"),
                }
                .to_owned(),
            );
        }
        if self.filter.scratch {
            what.push(tr("Scratch").to_owned());
        }
        if self.changed_by_ai.is_some() {
            what.push(tr("Changed by AI").to_owned());
        }
        if what.is_empty() {
            what.push(
                if self.filter.favorites {
                    tr("Starred")
                } else if self.filter.trash {
                    tr("Trash")
                } else {
                    tr("All")
                }
                .to_owned(),
            );
        }
        let picked: Vec<(SharedString, TagColor)> = {
            let library = self.library.read(cx);
            tags.iter()
                .filter_map(|id| library.tag(*id))
                .map(|tag| (format!("#{}", tag.name().as_str()).into(), tag.color()))
                .collect()
        };
        let sep = match self.filter.tag_match {
            TagMatch::All => " ",
            TagMatch::Any => trc("tag match", " or "),
        };
        let tags_text = picked
            .iter()
            .map(|(name, _)| name.to_string())
            .collect::<Vec<_>>()
            .join(sep);
        let hover = theme.hover;
        let clear = div()
            .id("filter-hint-clear")
            .role(gpui::Role::Button)
            .aria_label(tr("Clear filters"))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(27.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .child(crate::editor::icons::drawn(
                crate::editor::icons::menu::CLOSE,
                crate::editor::icons::Pen {
                    size: 15.,
                    weight: crate::editor::icons::menu::WEIGHT,
                    dash: None,
                },
                theme.muted,
            ))
            .child(probe("filter-hint-clear", 0))
            .on_click(cx.listener(|page, _, window, cx| {
                page.clear_filters();
                page.filter.query.clear();
                page.search.update(cx, |field, cx| field.set_text("", cx));
                window.focus(&page.list_focus, cx);
                cx.notify();
            }));
        Some(
            div()
                .id("active-filter-strip")
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.))
                .h(px(35.))
                .pl(px(10.))
                .pr(px(5.))
                .mx(px(4.))
                .text_size(px(12.))
                .text_color(theme.muted)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(format!("{} {tags_text}", what.join(" \u{b7} "))),
                )
                .child(clear)
                .child(probe("filter-hint", picked.len()))
                .into_any_element(),
        )
    }
}
