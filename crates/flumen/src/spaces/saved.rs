//! Saved filters: the picked tags, and the kind of note, kept under a name
//! at the top of the notes bar, where a click applies one. They are how
//! tags work as folders: a note can be in any number of them, and nothing
//! has to be filed. They are kept in the tabs file with the bar's width.

use crate::i18n::{tr, trc, tx};
use std::collections::BTreeSet;

use flumen_model::{Layout, NoteFilter, TagId, TagMatch};
use gpui::{
    AnyElement, App, ClickEvent, Context, Focusable, KeyDownEvent, Role, SharedString, Window, div,
    prelude::*, px,
};
use serde_json::{Value, json};

use super::tags::{Control, Popover};
use super::{BAR_WIDTH, Notice, SpacesPage};
use crate::platform;
use crate::replay::probe;
use crate::shell::AppLibrary;
use crate::text_field::{Cancelled, Submitted, TextField, on_left};
use crate::theme::Theme;

/// The notes bar's least and most width, which its right edge drags
/// between.
pub const BAR_MIN: f32 = 180.;
pub const BAR_MAX: f32 = 480.;

/// The most saved filters the bar keeps.
const MOST: usize = 24;
/// The longest name a saved filter takes, in characters.
const NAME_MAX: usize = 60;

/// `width` held between the bar's least and most, or the bar's default
/// width when it is no number.
pub fn bar_width(width: f32) -> f32 {
    if width.is_finite() {
        width.clamp(BAR_MIN, BAR_MAX)
    } else {
        BAR_WIDTH
    }
}

/// A filter kept under a name.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SavedFilter {
    pub name: String,
    pub kind: Option<Layout>,
    pub tags: BTreeSet<TagId>,
    /// Only the notes an AI app changed (**Changed by AI**).
    pub changed_by_ai: bool,
}

impl SavedFilter {
    /// Whether the bar lists what this filter does: its kind and its tags
    /// and nothing else picked, whatever the search or the order.
    pub fn applies(&self, filter: &NoteFilter, changed_by_ai: bool) -> bool {
        self.changed_by_ai == changed_by_ai
            && filter.kind == self.kind
            && filter.tags == self.tags
            && (filter.tag_match == TagMatch::All || self.tags.len() <= 1)
            && !filter.favorites
            && !filter.scratch
            && !filter.trash
    }

    /// How many active notes currently match this saved filter; for one
    /// with **Changed by AI**, only while `changed_by_ai` holds the notes
    /// an AI app changed, as the store last said.
    pub fn match_count(
        &self,
        library: &AppLibrary,
        changed_by_ai: Option<&std::collections::HashSet<flumen_model::SpaceId>>,
    ) -> Option<usize> {
        let changed = match (self.changed_by_ai, changed_by_ai) {
            (true, None) => return None,
            (true, Some(ids)) => Some(ids),
            (false, _) => None,
        };
        Some(
            library
                .active()
                .filter(|space| {
                    !space.is_inbox()
                        && self.kind.is_none_or(|kind| space.layout() == kind)
                        && self.tags.is_subset(space.tags())
                        && changed.is_none_or(|ids| ids.contains(&space.id()))
                })
                .count(),
        )
    }

    /// Whether it narrows the list at all.
    fn narrows(&self) -> bool {
        self.kind.is_some() || !self.tags.is_empty() || self.changed_by_ai
    }

    /// Whether the bar lists it on this system. One with **Changed by AI**
    /// is kept, unseen, where Flumen has no AI apps.
    pub fn is_here(&self) -> bool {
        platform::HAS_AI_APPS || !self.changed_by_ai
    }

    fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "kind": self.kind.map(kind_key),
            "tags": self.tags.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "changed_by_ai": self.changed_by_ai,
        })
    }

    /// Reads one back, keeping only the tags `live` says still exist.
    fn from_json(value: &Value, live: &impl Fn(TagId) -> bool) -> Option<Self> {
        let name = clean_name(value.get("name")?.as_str()?)?;
        let kind = match value.get("kind") {
            None | Some(Value::Null) => None,
            Some(kind) => Some(kind_from_key(kind.as_str()?)?),
        };
        let tags = value
            .get("tags")
            .and_then(Value::as_array)
            .map(|tags| {
                tags.iter()
                    .filter_map(Value::as_str)
                    .filter_map(TagId::parse_str)
                    .filter(|tag| live(*tag))
                    .collect()
            })
            .unwrap_or_default();
        let changed_by_ai = value
            .get("changed_by_ai")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let saved = SavedFilter {
            name,
            kind,
            tags,
            changed_by_ai,
        };
        saved.narrows().then_some(saved)
    }
}

pub fn to_json(filters: &[SavedFilter]) -> Value {
    Value::Array(filters.iter().map(SavedFilter::to_json).collect())
}

/// The saved filters in the tabs file, without the tags that are gone, and
/// without any filter that then narrows nothing.
pub fn from_json(value: Option<&Value>, live: impl Fn(TagId) -> bool) -> Vec<SavedFilter> {
    let Some(list) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|value| SavedFilter::from_json(value, &live))
        .take(MOST)
        .collect()
}

/// Takes `tag` out of every saved filter, or puts `into` in its place when
/// two tags merged, and drops the filters that then narrow nothing.
pub fn replace_tag(filters: &mut Vec<SavedFilter>, tag: TagId, into: Option<TagId>) {
    for saved in filters.iter_mut() {
        if saved.tags.remove(&tag)
            && let Some(into) = into
        {
            saved.tags.insert(into);
        }
    }
    filters.retain(SavedFilter::narrows);
}

fn kind_key(kind: Layout) -> &'static str {
    match kind {
        Layout::Pages => "pages",
        Layout::Canvas => "spaces",
        Layout::Pdf => "pdfs",
    }
}

/// A kind of note as the filter panel's toggles name it, in the language in
/// use: the name a filter gets until it is named is the person's from then on.
fn kind_label(kind: Layout) -> &'static str {
    match kind {
        Layout::Pages => tr("Note pages"),
        Layout::Canvas => tr("Note spaces"),
        Layout::Pdf => tr("PDFs"),
    }
}

fn kind_from_key(key: &str) -> Option<Layout> {
    match key {
        "pages" => Some(Layout::Pages),
        "spaces" => Some(Layout::Canvas),
        "pdfs" => Some(Layout::Pdf),
        _ => None,
    }
}

/// A name trimmed and cut to `NAME_MAX` characters, or `None` when blank.
fn clean_name(name: &str) -> Option<String> {
    let name: String = name.trim().chars().take(NAME_MAX).collect();
    let name = name.trim_end();
    (!name.is_empty()).then(|| name.to_owned())
}

/// What a filter is called until it is named: its kind, then its tags,
/// such as "Note pages, #work + #api".
pub fn default_name(kind: Option<Layout>, tags: &BTreeSet<TagId>, library: &AppLibrary) -> String {
    let tags: Vec<String> = library
        .tags()
        .filter(|tag| tags.contains(&tag.id()))
        .map(|tag| format!("#{}", tag.name().as_str()))
        .collect();
    let tags = tags.join(" + ");
    let name = match (kind.map(kind_label), tags.is_empty()) {
        (Some(kind), true) => kind.to_owned(),
        (Some(kind), false) => format!("{kind}, {tags}"),
        (None, _) => tags,
    };
    clean_name(&name).unwrap_or_else(|| trc("saved filter", "Filter").to_owned())
}

impl SpacesPage {
    /// The saved filter currently applied to `self.filter`, if any.
    pub(super) fn active_saved_filter(&self, cx: &App) -> Option<SavedFilter> {
        self.workspace
            .read(cx)
            .saved_filters()
            .iter()
            .find(|saved| saved.applies(&self.filter, self.changed_by_ai.is_some()))
            .cloned()
    }

    /// The saved filters rendered with stacked color dots and live match counts.
    /// A click applies one, a click on the active one clears it, a double-click
    /// or `F2` renames one, and its `x` or `Delete` removes it.
    pub(super) fn saved_rows(
        &mut self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let filters = self.workspace.read(cx).saved_filters().to_vec();
        if !filters.iter().any(SavedFilter::is_here) {
            return None;
        }
        let (hover, accent) = (theme.hover, theme.accent);
        let renaming = match &self.popover {
            Some(Popover::SaveFilter {
                at: Some(at),
                field,
                ..
            }) => Some((*at, field.clone())),
            _ => None,
        };
        let rows: Vec<AnyElement> = filters
            .into_iter()
            .enumerate()
            .filter(|(_, saved)| saved.is_here())
            .map(|(k, saved)| {
                if let Some((_, field)) = renaming.as_ref().filter(|(at, _)| *at == k) {
                    return div()
                        .relative()
                        .child(field.clone())
                        .child(probe("saved-filter-field", 0))
                        .into_any_element();
                }
                let on = saved.applies(&self.filter, self.changed_by_ai.is_some());
                let handle = self.controls.handle(Control::Saved(k), cx);
                let hovered = self.saved_hover == Some(k);
                let (dots_colors, match_count) = {
                    let library = self.library.read(cx);
                    let dots: Vec<gpui::Hsla> = saved
                        .tags
                        .iter()
                        .filter_map(|id| library.tag(*id))
                        .take(4)
                        .map(|tag| theme.tag_dot(tag.color()))
                        .collect();
                    (
                        dots,
                        saved.match_count(library, self.changed_by_ai.as_ref()),
                    )
                };
                let dots = if dots_colors.is_empty() {
                    div()
                        .flex_none()
                        .size(px(7.))
                        .rounded(px(4.))
                        .bg(if on { theme.accent } else { theme.faint })
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .children(dots_colors.into_iter().enumerate().map(|(ix, dot)| {
                            div()
                                .size(px(8.))
                                .rounded(px(4.))
                                .bg(dot)
                                .border_1()
                                .border_color(theme.surface)
                                .when(ix > 0, |d| d.ml(px(-2.5)))
                        }))
                        .into_any_element()
                };
                let remove = (hovered || handle.is_focused(window)).then(|| {
                    div()
                        .id(("saved-filter-remove", k))
                        .relative()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(18.))
                        .rounded(px(crate::ui::R1))
                        .text_color(theme.ink_3)
                        .hover(move |s| s.bg(hover))
                        .child(crate::ui::glyph(crate::editor::icons::CLOSE, 12.))
                        .child(probe("saved-filter-remove", k))
                        .cursor_pointer()
                        .on_click(cx.listener(move |page, _, window, cx| {
                            cx.stop_propagation();
                            page.remove_saved(k, window, cx);
                        }))
                });
                div()
                    .id(("saved-filter", k))
                    .track_focus(&handle)
                    .role(Role::Button)
                    .aria_label(SharedString::from(trf!(
                        "Saved filter {name}",
                        name = saved.name
                    )))
                    .aria_selected(on)
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .h(px(28.))
                    .pl(px(8.))
                    .pr(px(6.))
                    .rounded(px(crate::ui::R2))
                    .border_1()
                    .border_color(if on { theme.accent } else { theme.edge })
                    .bg(if on { theme.selected } else { theme.surface })
                    .text_size(px(crate::ui::TEXT_SM))
                    .when(on, |row| row.font_weight(gpui::FontWeight::SEMIBOLD))
                    .text_color(theme.text)
                    .cursor_pointer()
                    .when(!on, |row| {
                        row.hover(move |s| s.border_color(theme.border).bg(hover))
                    })
                    .focus_visible(move |s| s.border_color(accent))
                    .child(dots)
                    .child(div().flex_1().min_w_0().truncate().child(saved.name))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(10.5))
                            .text_color(theme.faint)
                            .children(match_count.map(|n| n.to_string())),
                    )
                    .children(remove)
                    .child(probe("saved-filter", k))
                    .on_hover(cx.listener(move |page, hovered: &bool, _, cx| {
                        let now = hovered.then_some(k);
                        if page.saved_hover != now && (*hovered || page.saved_hover == Some(k)) {
                            page.saved_hover = now;
                            cx.notify();
                        }
                    }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                        if event.click_count() == 2 {
                            page.start_saved_name(Some(k), window, cx);
                        } else {
                            page.apply_saved(k, cx);
                        }
                    }))
                    .on_key_down(cx.listener(move |page, event: &KeyDownEvent, window, cx| {
                        match event.keystroke.key.as_str() {
                            "delete" => page.remove_saved(k, window, cx),
                            "f2" => page.start_saved_name(Some(k), window, cx),
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                    .into_any_element()
            })
            .collect();
        Some(
            div()
                .id("saved-filters")
                .role(Role::Group)
                .aria_label(tr("Saved filters"))
                .relative()
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(3.))
                .child(probe("saved-filters", rows.len()))
                .children(rows)
                .into_any_element(),
        )
    }

    /// The filter panel's Save filter, while the picked tags or kind are
    /// not saved yet, or the name field it opens.
    pub(super) fn save_filter_button(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if let Some(Popover::SaveFilter {
            at: None, field, ..
        }) = &self.popover
        {
            // A row of its own, as wide as the panel: the name field with
            // the suggested name picked, a Save button, and what the keys
            // do, so it reads as a question and not an empty box.
            let field = field.clone();
            let save = crate::ui::button_frame(
                div()
                    .id("save-filter-confirm")
                    .role(Role::Button)
                    .aria_label(tr("Save this filter")),
                crate::ui::Kind::Primary,
                crate::ui::Size::Small,
                true,
                theme,
            )
            .child(tr("Save"))
            .child(probe("save-filter-confirm", 0))
            // The field keeps the keys, so its blur doesn't close it
            // before the click lands.
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.prevent_default();
            })
            .cursor_pointer()
            .on_click(cx.listener({
                let field = field.clone();
                move |page, _, window, cx| {
                    let text = field.read(cx).text().to_owned();
                    page.finish_saved_name(None, &text, window, cx);
                }
            }));
            return Some(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.muted)
                            .child(tr("Name this filter")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w(px(120.))
                                    .child(field)
                                    .child(probe("save-filter-field", 0)),
                            )
                            .child(save),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme.faint)
                            .child(tr("Enter saves \u{b7} Esc cancels")),
                    )
                    .into_any_element(),
            );
        }
        let filter = &self.filter;
        let ai = self.changed_by_ai.is_some();
        let saveable = (filter.kind.is_some() || !filter.tags.is_empty() || ai)
            && !filter.favorites
            && !filter.scratch
            && !filter.trash;
        let saved = self.workspace.read(cx).saved_filters();
        if !saveable || saved.len() >= MOST || saved.iter().any(|s| s.applies(filter, ai)) {
            return None;
        }
        let handle = self.controls.handle(Control::SaveFilter, cx);
        let (hover, accent) = (theme.hover, theme.accent);
        Some(
            div()
                .id("filter-save")
                .track_focus(&handle)
                .role(Role::Button)
                .aria_label(tr("Save filter"))
                .relative()
                .flex()
                .items_center()
                .justify_center()
                // The design's + Save filter.
                .gap(px(7.))
                .h(px(36.))
                .px(px(9.))
                .rounded(px(crate::ui::R2))
                .border_1()
                .border_color(gpui::transparent_black())
                .text_size(px(13.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .focus_visible(move |s| s.border_color(accent))
                .child(crate::context_menu::menu_icon(
                    crate::editor::icons::menu::PLUS,
                    theme.text,
                ))
                .child(tr("Save filter"))
                .child(probe("filter-save", 0))
                .on_click(
                    cx.listener(|page, _, window, cx| page.start_saved_name(None, window, cx)),
                )
                .into_any_element(),
        )
    }

    /// Opens the name field for a new saved filter, `at: None`, or for the
    /// saved filter at `at`. Enter keeps the name, a blank one the default.
    pub(super) fn start_saved_name(
        &mut self,
        at: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = match at {
            Some(k) => match self.workspace.read(cx).saved_filters().get(k) {
                Some(saved) => saved.name.clone(),
                None => return,
            },
            None => default_name(self.filter.kind, &self.filter.tags, self.library.read(cx)),
        };
        let field = cx.new(|cx| {
            let mut field = TextField::new(tx("Filter name"), cx)
                .compact()
                .named(tx("Filter name"));
            field.set_text(&name, cx);
            field.select_whole(cx);
            field
        });
        cx.subscribe_in(
            &field,
            window,
            move |page, field, _: &Submitted, window, cx| {
                let text = field.read(cx).text().to_owned();
                page.finish_saved_name(at, &text, window, cx);
            },
        )
        .detach();
        cx.subscribe_in(&field, window, |page, _, _: &Cancelled, window, cx| {
            page.close_popover(true, window, cx);
        })
        .detach();
        let _blur = on_left(&field, window, cx, |page, window, cx| {
            if matches!(page.popover, Some(Popover::SaveFilter { .. })) {
                page.popover = None;
                cx.notify();
                if window.focused(cx).is_none() {
                    window.focus(&page.list_focus, cx);
                }
            }
        });
        window.focus(&field.focus_handle(cx), cx);
        self.clear_notice(cx);
        self.popover = Some(Popover::SaveFilter { at, field, _blur });
        cx.notify();
    }

    fn finish_saved_name(
        &mut self,
        at: Option<usize>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.popover = None;
        let (kind, tags) = (self.filter.kind, self.filter.tags.clone());
        let changed_by_ai = self.changed_by_ai.is_some();
        let mut fallback = default_name(kind, &tags, self.library.read(cx));
        if changed_by_ai {
            fallback = match kind.is_none() && tags.is_empty() {
                true => "Changed by AI".to_owned(),
                false => format!("{fallback}, changed by AI"),
            };
        }
        let name = clean_name(text).unwrap_or(fallback);
        let mut landed = at;
        self.workspace.update(cx, |workspace, cx| {
            workspace.edit_saved_filters(cx, |filters| match at {
                Some(k) => {
                    if let Some(saved) = filters.get_mut(k) {
                        saved.name = name.clone();
                    }
                }
                None if filters.len() < MOST => {
                    filters.push(SavedFilter {
                        name: name.clone(),
                        kind,
                        tags,
                        changed_by_ai,
                    });
                    landed = Some(filters.len() - 1);
                }
                None => {}
            });
        });
        if at.is_none() && landed.is_some() {
            self.notice = Some(Notice::Brief(trf!(
                "Saved the filter \u{201c}{name}\u{201d}.",
                name = name
            )));
        }
        match landed {
            Some(k) => self.controls.focus(Control::Saved(k), window, cx),
            None => window.focus(&self.list_focus, cx),
        }
        cx.notify();
    }

    /// Applies the saved filter at `k`, or clears it when it applies
    /// already. The search and the order stay.
    fn apply_saved(&mut self, k: usize, cx: &mut Context<Self>) {
        let Some(saved) = self.workspace.read(cx).saved_filters().get(k).cloned() else {
            return;
        };
        let ai_on = self.changed_by_ai.is_some();
        let applies = saved.applies(&self.filter, ai_on);
        // **Changed by AI** is the bar's own state, kept with the filter.
        let want_ai = !applies && saved.changed_by_ai;
        if want_ai != ai_on {
            self.set_changed_by_ai(want_ai, cx);
        }
        let library = self.library.read(cx);
        let filter = &mut self.filter;
        if applies {
            filter.kind = None;
            filter.tags.clear();
        } else {
            filter.kind = saved.kind;
            filter.tags = saved
                .tags
                .iter()
                .copied()
                .filter(|tag| library.tag(*tag).is_some())
                .collect();
            filter.tag_match = TagMatch::All;
            // A saved filter shows no place but the AI view, which stays.
            if !self.ai_only() {
                self.set_place(None);
            }
        }
        self.delete_armed = None;
        self.empty_trash_armed = false;
        self.clear_notice(cx);
        self.popover = None;
        cx.notify();
    }

    fn remove_saved(&mut self, k: usize, window: &mut Window, cx: &mut Context<Self>) {
        let mut left = 0;
        self.workspace.update(cx, |workspace, cx| {
            workspace.edit_saved_filters(cx, |filters| {
                if k < filters.len() {
                    filters.remove(k);
                }
                left = filters.len();
            });
        });
        self.saved_hover = None;
        if matches!(self.popover, Some(Popover::SaveFilter { at: Some(_), .. })) {
            self.popover = None;
        }
        match left.checked_sub(1) {
            Some(last) => self.controls.focus(Control::Saved(k.min(last)), window, cx),
            None => window.focus(&self.list_focus, cx),
        }
        cx.notify();
    }

    /// Takes a deleted tag out of the saved filters, or for a merge puts
    /// the tag it merged into in its place.
    pub(super) fn saved_tag_gone(
        &mut self,
        tag: TagId,
        into: Option<TagId>,
        cx: &mut Context<Self>,
    ) {
        self.workspace.update(cx, |workspace, cx| {
            workspace.edit_saved_filters(cx, |filters| replace_tag(filters, tag, into));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(n: u8) -> TagId {
        TagId::from_bytes(&[n; 16]).unwrap()
    }

    #[test]
    fn a_saved_filter_reads_back_without_its_gone_tags() {
        let saved = vec![
            SavedFilter {
                name: "Work API".into(),
                kind: Some(Layout::Pages),
                tags: [tag(1), tag(2)].into(),
                changed_by_ai: false,
            },
            SavedFilter {
                name: "Only gone".into(),
                kind: None,
                tags: [tag(3)].into(),
                changed_by_ai: false,
            },
        ];
        let text = to_json(&saved).to_string();
        let value: Value = serde_json::from_str(&text).unwrap();
        let back = from_json(Some(&value), |t| t != tag(2) && t != tag(3));
        assert_eq!(
            back,
            vec![SavedFilter {
                name: "Work API".into(),
                kind: Some(Layout::Pages),
                tags: [tag(1)].into(),
                changed_by_ai: false,
            }],
            "a gone tag leaves, and a filter left with nothing goes"
        );
        assert!(
            from_json(
                Some(&json!([{"name": " ", "tags": []}, 3, {"kind": "x"}])),
                |_| true
            )
            .is_empty()
        );
        assert!(from_json(None, |_| true).is_empty());
    }

    #[test]
    fn a_saved_filter_applies_only_to_its_own_kind_and_tags() {
        let saved = SavedFilter {
            name: "Work".into(),
            kind: None,
            tags: [tag(1), tag(2)].into(),
            changed_by_ai: false,
        };
        let mut filter = NoteFilter {
            tags: [tag(1), tag(2)].into(),
            query: "plan".into(),
            ..NoteFilter::default()
        };
        assert!(saved.applies(&filter, false), "the search doesn't count");
        filter.favorites = true;
        assert!(!saved.applies(&filter, false));
        filter.favorites = false;
        filter.tags.remove(&tag(2));
        assert!(!saved.applies(&filter, false));
        // One kept with **Changed by AI** applies only with it on.
        filter.tags.insert(tag(2));
        let ai = SavedFilter {
            changed_by_ai: true,
            ..saved.clone()
        };
        assert!(ai.applies(&filter, true) && !ai.applies(&filter, false));
        assert!(!saved.applies(&filter, true));
        // Changed by AI alone is a filter worth keeping, and reads back.
        let only = SavedFilter {
            name: "AI".into(),
            kind: None,
            tags: BTreeSet::new(),
            changed_by_ai: true,
        };
        let back = from_json(Some(&to_json(std::slice::from_ref(&only))), |_| true);
        assert_eq!(back, vec![only]);
    }

    #[test]
    fn a_merged_tag_takes_the_place_of_the_old_one() {
        let mut filters = vec![
            SavedFilter {
                name: "A".into(),
                kind: None,
                tags: [tag(1), tag(2)].into(),
                changed_by_ai: false,
            },
            SavedFilter {
                name: "B".into(),
                kind: None,
                tags: [tag(1)].into(),
                changed_by_ai: false,
            },
        ];
        replace_tag(&mut filters, tag(1), Some(tag(3)));
        assert_eq!(filters[0].tags, [tag(2), tag(3)].into());
        assert_eq!(filters[1].tags, [tag(3)].into());
        replace_tag(&mut filters, tag(3), None);
        assert_eq!(filters.len(), 1, "B narrowed nothing once its tag went");
    }

    #[test]
    fn the_bar_width_stays_in_its_range() {
        assert_eq!(bar_width(10.), BAR_MIN);
        assert_eq!(bar_width(9_000.), BAR_MAX);
        assert_eq!(bar_width(300.), 300.);
        assert_eq!(bar_width(f32::NAN), BAR_WIDTH);
        assert_eq!(clean_name(&"x".repeat(80)).unwrap().len(), NAME_MAX);
    }
}
