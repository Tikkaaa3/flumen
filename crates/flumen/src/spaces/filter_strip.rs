//! The chips under the notes bar's top row that show what narrows the
//! list, each one click from removal, and the live tag counts the filter
//! panel shows.

use std::collections::{BTreeSet, HashMap};

use flumen_model::{Layout, NoteFilter, Space, TagColor, TagId, TagMatch};
use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};

use super::SpacesPage;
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
    /// Active filter summary chips shown under the top bar while filters
    /// are on, so every filter stays one click away from removal.
    pub(super) fn active_filter_strip(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tags: Vec<TagId> = self.filter.tags.iter().copied().collect();
        // Starred shows on its own row at the top of the list, which
        // clears it as it sets it, so it needs no chip here.
        let has_any = self.filter.kind.is_some()
            || self.filter.scratch
            || self.changed_by_ai.is_some()
            || !tags.is_empty();
        if self.filter.trash || !has_any {
            return None;
        }
        let mut chips: Vec<AnyElement> = Vec::new();
        if let Some(kind) = self.filter.kind {
            let label = match kind {
                Layout::Pages => "Pages",
                Layout::Canvas => "Spaces",
                Layout::Pdf => "PDFs",
            };
            chips.push(
                div()
                    .id("active-chip-kind")
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(20.))
                    .px(px(7.))
                    .rounded(px(10.))
                    .bg(theme.selected)
                    .text_size(px(10.5))
                    .text_color(theme.text)
                    .cursor_pointer()
                    .child(format!("{label} \u{00d7}"))
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.filter.kind = None;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        if self.filter.scratch {
            chips.push(
                div()
                    .id("active-chip-scratch")
                    .flex()
                    .items_center()
                    .h(px(20.))
                    .px(px(7.))
                    .rounded(px(10.))
                    .bg(theme.selected)
                    .text_size(px(10.5))
                    .text_color(theme.text)
                    .cursor_pointer()
                    .child("Scratch \u{00d7}")
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.filter.scratch = false;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        if self.changed_by_ai.is_some() {
            chips.push(
                div()
                    .id("active-chip-changed-by-ai")
                    .flex()
                    .items_center()
                    .h(px(20.))
                    .px(px(7.))
                    .rounded(px(10.))
                    .bg(theme.selected)
                    .text_size(px(10.5))
                    .text_color(theme.text)
                    .cursor_pointer()
                    .child("Changed by AI \u{00d7}")
                    .on_click(cx.listener(|page, _, _, cx| page.set_changed_by_ai(false, cx)))
                    .into_any_element(),
            );
        }
        let picked_tags: Vec<(TagId, SharedString, TagColor)> = {
            let library = self.library.read(cx);
            tags.iter()
                .filter_map(|id| library.tag(*id))
                .map(|tag| (tag.id(), tag.name().as_str().to_owned().into(), tag.color()))
                .collect()
        };
        for (id, name, color) in picked_tags {
            // Neutral, with the tag's colour only in its dot.
            let dot = theme.tag_dot(color);
            chips.push(
                div()
                    .id(SharedString::from(format!("active-chip-{id}")))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(20.))
                    .px(px(7.))
                    .rounded(px(10.))
                    .bg(theme.selected)
                    .text_size(px(10.5))
                    .text_color(theme.text)
                    .cursor_pointer()
                    .child(div().flex_none().size(px(6.)).rounded(px(3.)).bg(dot))
                    .child(format!("#{name} \u{00d7}"))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.filter.tags.remove(&id);
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        if self.filter.tags.len() >= 2 {
            let logic_label = match self.filter.tag_match {
                TagMatch::All => "Match all",
                TagMatch::Any => "Match any",
            };
            chips.push(
                div()
                    .id("active-chip-logic")
                    .flex()
                    .items_center()
                    .h(px(20.))
                    .px(px(7.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .text_size(px(10.))
                    .text_color(theme.muted)
                    .cursor_pointer()
                    .child(logic_label)
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.filter.tag_match = match page.filter.tag_match {
                            TagMatch::All => TagMatch::Any,
                            TagMatch::Any => TagMatch::All,
                        };
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        Some(
            div()
                .id("active-filter-strip")
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(px(4.))
                .px(px(9.))
                .pb(px(6.))
                .children(chips)
                .into_any_element(),
        )
    }
}
