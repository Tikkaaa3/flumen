//! Saved filters: the picked tags, and the kind of note, kept under a name
//! at the top of the notes bar, where a click applies one. They are how
//! tags work as folders: a note can be in any number of them, and nothing
//! has to be filed. They are kept in the tabs file with the bar's width.

use std::collections::{BTreeSet, HashMap};

use focus_model::{Layout, NoteFilter, TagId, TagMatch};
use gpui::{
    AnyElement, App, ClickEvent, Context, Focusable, KeyDownEvent, Role, SharedString, Window, div,
    prelude::*, px,
};
use serde_json::{Value, json};

use super::tags::{Control, Popover};
use super::{BAR_WIDTH, Notice, SpacesPage};
use crate::platform::{CAPTION_FONT, GLYPH_CLOSE};
use crate::replay::probe;
use crate::shell::AppLibrary;
use crate::text_field::{Cancelled, Submitted, TextField};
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
}

impl SavedFilter {
    /// Whether the bar lists what this filter does: its kind and its tags
    /// and nothing else picked, whatever the search or the order.
    pub fn applies(&self, filter: &NoteFilter) -> bool {
        filter.kind == self.kind
            && filter.tags == self.tags
            && (filter.tag_match == TagMatch::All || self.tags.len() <= 1)
            && !filter.favorites
            && !filter.scratch
            && !filter.trash
    }

    /// How many active notes currently match this saved filter.
    pub fn match_count(&self, library: &AppLibrary) -> usize {
        library
            .active()
            .filter(|space| {
                !space.is_inbox()
                    && self.kind.is_none_or(|kind| space.layout() == kind)
                    && self.tags.is_subset(space.tags())
            })
            .count()
    }

    /// Whether it narrows the list at all.
    fn narrows(&self) -> bool {
        self.kind.is_some() || !self.tags.is_empty()
    }

    fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "kind": self.kind.map(kind_key),
            "tags": self.tags.iter().map(ToString::to_string).collect::<Vec<_>>(),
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
        let saved = SavedFilter { name, kind, tags };
        saved.narrows().then_some(saved)
    }
}

pub fn to_json(filters: &[SavedFilter]) -> Value {
    Value::Array(filters.iter().map(SavedFilter::to_json).collect())
}

/// Persists dragged tag node positions (normalized `0..1` coordinates) to JSON.
pub fn tag_positions_to_json(positions: &HashMap<TagId, (f32, f32)>) -> Value {
    let mut map = serde_json::Map::new();
    for (tag, &(x, y)) in positions {
        if x.is_finite() && y.is_finite() {
            map.insert(tag.to_string(), json!([x, y]));
        }
    }
    Value::Object(map)
}

/// Reads dragged tag node positions back, keeping only live tags and finite coords.
pub fn tag_positions_from_json(
    value: Option<&Value>,
    live: impl Fn(TagId) -> bool,
) -> HashMap<TagId, (f32, f32)> {
    let Some(map) = value.and_then(Value::as_object) else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    for (key, pair) in map {
        let Some(tag) = TagId::parse_str(key).filter(|tag| live(*tag)) else {
            continue;
        };
        let Some(arr) = pair.as_array() else {
            continue;
        };
        if arr.len() == 2
            && let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64())
            && x.is_finite()
            && y.is_finite()
        {
            out.insert(tag, ((x as f32).clamp(0.08, 0.92), (y as f32).clamp(0.08, 0.84)));
        }
    }
    out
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

/// A kind of note as the filter panel's toggles name it.
fn kind_label(kind: Layout) -> &'static str {
    match kind {
        Layout::Pages => "Note pages",
        Layout::Canvas => "Note spaces",
        Layout::Pdf => "PDFs",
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
    clean_name(&name).unwrap_or_else(|| "Filter".to_owned())
}

impl SpacesPage {
    /// The saved filter currently applied to `self.filter`, if any.
    pub(super) fn active_saved_filter(&self, cx: &App) -> Option<SavedFilter> {
        self.workspace
            .read(cx)
            .saved_filters()
            .iter()
            .find(|saved| saved.applies(&self.filter))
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
        if filters.is_empty() {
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
            .map(|(k, saved)| {
                if let Some((_, field)) = renaming.as_ref().filter(|(at, _)| *at == k) {
                    return div()
                        .relative()
                        .child(field.clone())
                        .child(probe("saved-filter-field", 0))
                        .into_any_element();
                }
                let on = saved.applies(&self.filter);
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
                    (dots, saved.match_count(library))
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
                        .rounded(px(4.))
                        .font_family(CAPTION_FONT)
                        .text_size(px(8.))
                        .text_color(theme.muted)
                        .hover(move |s| s.bg(hover))
                        .child(GLYPH_CLOSE)
                        .child(probe("saved-filter-remove", k))
                        .on_click(cx.listener(move |page, _, window, cx| {
                            cx.stop_propagation();
                            page.remove_saved(k, window, cx);
                        }))
                });
                div()
                    .id(("saved-filter", k))
                    .track_focus(&handle)
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("Saved filter {}", saved.name)))
                    .aria_selected(on)
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .h(px(28.))
                    .pl(px(8.))
                    .pr(px(6.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(if on { theme.accent } else { theme.edge })
                    .bg(if on { theme.selected } else { theme.surface })
                    .text_size(px(11.5))
                    .when(on, |row| row.font_weight(gpui::FontWeight::SEMIBOLD))
                    .text_color(theme.text)
                    .cursor_pointer()
                    .when(!on, |row| row.hover(move |s| s.border_color(theme.border).bg(hover)))
                    .focus_visible(move |s| s.border_color(accent))
                    .child(dots)
                    .child(div().flex_1().min_w_0().truncate().child(saved.name))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(10.5))
                            .text_color(theme.faint)
                            .child(match_count.to_string()),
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
                .aria_label("Saved filters")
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
            let accent = theme.accent;
            let save = div()
                .id("save-filter-confirm")
                .role(Role::Button)
                .aria_label("Save this filter")
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .h(px(28.))
                .px(px(10.))
                .rounded(px(7.))
                .bg(accent)
                .text_size(px(12.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(gpui::white())
                .cursor_pointer()
                .hover(move |s| s.opacity(0.9))
                .child("Save")
                .child(probe("save-filter-confirm", 0))
                // The field keeps the keys, so its blur doesn't close it
                // before the click lands.
                .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                    window.prevent_default();
                })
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
                            .child("Name this filter"),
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
                            .child("Enter saves \u{b7} Esc cancels"),
                    )
                    .into_any_element(),
            );
        }
        let filter = &self.filter;
        let saveable = (filter.kind.is_some() || !filter.tags.is_empty())
            && !filter.favorites
            && !filter.scratch
            && !filter.trash;
        let saved = self.workspace.read(cx).saved_filters();
        if !saveable || saved.len() >= MOST || saved.iter().any(|s| s.applies(filter)) {
            return None;
        }
        let handle = self.controls.handle(Control::SaveFilter, cx);
        let (hover, accent) = (theme.hover, theme.accent);
        Some(
            div()
                .id("filter-save")
                .track_focus(&handle)
                .role(Role::Button)
                .aria_label("Save filter")
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .h(px(26.))
                .px(px(10.))
                .rounded(px(7.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .text_size(px(12.))
                .text_color(theme.text)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .focus_visible(move |s| s.border_color(accent))
                .child("Save filter")
                .child(probe("filter-save", 0))
                .on_click(
                    cx.listener(|page, _, window, cx| page.start_saved_name(None, window, cx)),
                )
                .into_any_element(),
        )
    }

    /// Opens the name field for a new saved filter, `at: None`, or for the
    /// saved filter at `at`. Enter keeps the name, a blank one the default.
    pub(super) fn start_saved_name(&mut self, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let name = match at {
            Some(k) => match self.workspace.read(cx).saved_filters().get(k) {
                Some(saved) => saved.name.clone(),
                None => return,
            },
            None => default_name(self.filter.kind, &self.filter.tags, self.library.read(cx)),
        };
        let field = cx.new(|cx| {
            let mut field = TextField::new("Filter name", cx)
                .compact()
                .named("Filter name");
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
        let _blur = cx.on_blur(&field.focus_handle(cx), window, |page, window, cx| {
            if matches!(page.popover, Some(Popover::SaveFilter { .. })) {
                page.popover = None;
                cx.notify();
                if window.focused(cx).is_none() {
                    window.focus(&page.list_focus, cx);
                }
            }
        });
        window.focus(&field.focus_handle(cx), cx);
        self.notice = None;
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
        let fallback = default_name(kind, &tags, self.library.read(cx));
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
                    });
                    landed = Some(filters.len() - 1);
                }
                None => {}
            });
        });
        if at.is_none() && landed.is_some() {
            self.notice = Some(Notice::Brief(format!(
                "Saved the filter \u{201c}{name}\u{201d}."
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
        let library = self.library.read(cx);
        let filter = &mut self.filter;
        if saved.applies(filter) {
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
            filter.favorites = false;
            filter.scratch = false;
            filter.trash = false;
        }
        self.delete_armed = None;
        self.empty_trash_armed = false;
        self.notice = None;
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
            },
            SavedFilter {
                name: "Only gone".into(),
                kind: None,
                tags: [tag(3)].into(),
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
        };
        let mut filter = NoteFilter {
            tags: [tag(1), tag(2)].into(),
            query: "plan".into(),
            ..NoteFilter::default()
        };
        assert!(saved.applies(&filter), "the search doesn't count");
        filter.favorites = true;
        assert!(!saved.applies(&filter));
        filter.favorites = false;
        filter.tags.remove(&tag(2));
        assert!(!saved.applies(&filter));
    }

    #[test]
    fn a_merged_tag_takes_the_place_of_the_old_one() {
        let mut filters = vec![
            SavedFilter {
                name: "A".into(),
                kind: None,
                tags: [tag(1), tag(2)].into(),
            },
            SavedFilter {
                name: "B".into(),
                kind: None,
                tags: [tag(1)].into(),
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

    #[test]
    fn dragged_tag_positions_roundtrip_and_drop_gone_tags() {
        let mut map = HashMap::new();
        map.insert(tag(1), (0.35, 0.42));
        map.insert(tag(2), (0.80, 0.25));
        let json = tag_positions_to_json(&map);
        let back = tag_positions_from_json(Some(&json), |t| t == tag(1));
        assert_eq!(back.len(), 1);
        let (x, y) = back[&tag(1)];
        assert!((x - 0.35).abs() < 1e-4 && (y - 0.42).abs() < 1e-4);
    }
}
