//! **Outline**: a slim list of a note page's headings at its right edge,
//! opened from the note's `...` menu or `Ctrl+P`. The heading in view is
//! marked as the page scrolls, and a click puts the caret at a heading and
//! brings it into view. It stays open for that note until it is closed,
//! for the rest of the run.

use crate::i18n::tr;
use std::collections::HashSet;

use flumen_model::{BlockKind, HeadingLevel, SpaceId};
use gpui::{
    AnyElement, App, ClickEvent, Context, Global, KeyDownEvent, Role, SharedString, Window, div,
    prelude::*, px,
};

use super::DocumentEditor;
use super::surface::Spot;
use crate::keys;
use crate::replay::probe;
use crate::rows::Affinity;
use crate::theme::Theme;

/// The notes whose outline is open.
#[derive(Default)]
pub struct OutlineOpen(HashSet<SpaceId>);

impl Global for OutlineOpen {}

/// Opens `space`'s outline, or closes it when it is open.
pub fn toggle(space: SpaceId, cx: &mut App) {
    let open = &mut cx.default_global::<OutlineOpen>().0;
    if !open.remove(&space) {
        open.insert(space);
    }
    cx.refresh_windows();
}

/// Whether `space`'s outline is open.
pub fn is_open(space: SpaceId, cx: &App) -> bool {
    cx.try_global::<OutlineOpen>()
        .is_some_and(|open| open.0.contains(&space))
}

const WIDTH: f32 = 208.;
/// How far down the outline sits, under the note's corner.
pub(super) const TOP: f32 = 96.;

/// One heading: its block, its level, and its text.
struct Heading {
    block: flumen_model::BlockId,
    level: HeadingLevel,
    text: SharedString,
}

impl DocumentEditor {
    /// The page's headings in order, and which one is in view: the last
    /// whose top has scrolled above the middle of the view, where a jump to
    /// a heading puts it, else the first.
    fn headings(&self, cx: &App) -> (Vec<Heading>, Option<usize>) {
        let headings: Vec<Heading> = self
            .document(cx)
            .iter()
            .filter_map(|(block, _)| match block.kind() {
                BlockKind::Heading(level) => Some(Heading {
                    block: block.id(),
                    level,
                    text: match block.text().trim() {
                        "" => tr("Untitled heading").into(),
                        text => text.to_owned().into(),
                    },
                }),
                _ => None,
            })
            .collect();
        let Some(frame) = self.frame.as_ref() else {
            return (headings, None);
        };
        let view = self.view.page_bounds();
        let line = view.top() + view.size.height / 2.;
        let tops = headings.iter().map(|heading| {
            let block = frame.index_of(heading.block)?;
            let rect = frame.caret_rect(Spot { block, offset: 0 }, Affinity::Downstream)?;
            Some(rect.0.top())
        });
        let mut current = (!headings.is_empty()).then_some(0);
        for (ix, top) in tops.enumerate() {
            match top {
                Some(top) if top <= line => current = Some(ix),
                Some(_) => break,
                None => {}
            }
        }
        (headings, current)
    }

    /// Gives the open outline the keys: it sits past the note's text, which
    /// keeps `Tab`.
    pub fn focus_outline(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.outline_keys, cx);
    }

    /// The outline at the page's right edge, while it is open for this
    /// note page.
    pub(super) fn outline(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.canvas.is_some() || self.pdf || !is_open(self.space, cx) {
            return None;
        }
        let (headings, current) = self.headings(cx);
        let space = self.space;
        let (hover, muted, text, accent) = (theme.hover, theme.muted, theme.text, theme.accent);
        let empty = headings.is_empty();
        let rows = headings.into_iter().enumerate().map(|(ix, heading)| {
            let on = current == Some(ix);
            let indent = match heading.level {
                HeadingLevel::One => 0.,
                HeadingLevel::Two => 12.,
                HeadingLevel::Three => 24.,
            };
            let block = heading.block;
            let row = div().id(("outline-row", ix));
            keys::tab_stop(row, Role::Link, heading.text.clone(), theme)
                .flex()
                .items_center()
                .h(px(24.))
                .pl(px(8. + indent))
                .pr(px(6.))
                .rounded(px(crate::ui::R1))
                .text_size(px(crate::ui::TEXT))
                .text_color(if on { text } else { muted })
                .hover(move |s| s.bg(hover).text_color(text))
                .when(on, |row| {
                    row.child(
                        div()
                            .absolute()
                            .left(px(indent))
                            .top(px(6.))
                            .w(px(2.))
                            .h(px(12.))
                            .rounded(px(1.))
                            .bg(accent),
                    )
                })
                .child(probe("outline-row", ix))
                .when(on, |row| row.child(probe("outline-current", ix)))
                .child(div().min_w_0().truncate().child(heading.text))
                .cursor_pointer()
                .on_click(cx.listener(move |editor, _, window: &mut Window, cx| {
                    editor.jump_to(block, 0, window, cx);
                    window.focus(&editor.focus, cx);
                }))
        });
        let close = div().id("outline-close");
        let close = keys::tab_stop(close, Role::Button, tr("Close the outline"), theme)
            .flex()
            .items_center()
            .justify_center()
            .size(px(20.))
            .rounded(px(crate::ui::R2))
            .text_color(muted)
            .hover(move |s| s.bg(hover))
            .child(crate::ui::glyph(
                crate::editor::icons::CLOSE,
                crate::ui::ICON_SM,
            ))
            .child(probe("outline-close", 0))
            .cursor_pointer()
            .on_click(cx.listener(move |editor, event: &ClickEvent, window, cx| {
                toggle(space, cx);
                if matches!(event, ClickEvent::Keyboard(_)) {
                    window.focus(&editor.focus, cx);
                }
            }));
        Some(
            div()
                .id("outline")
                .role(Role::Navigation)
                .aria_label(tr("Outline"))
                .track_focus(&self.outline_keys)
                // Escape gives the note the keys; the outline stays.
                .on_key_down(cx.listener(|editor, event: &KeyDownEvent, window, cx| {
                    if keys::is_escape(event) {
                        cx.stop_propagation();
                        window.focus(&editor.focus, cx);
                    }
                }))
                .absolute()
                .top(px(TOP))
                .right(px(12.))
                .w(px(WIDTH))
                .max_h(self.outline_height(cx))
                .flex()
                .flex_col()
                .p(px(6.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.raised)
                .occlude()
                .child(probe("outline", 0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .pl(px(8.))
                        .pb(px(4.))
                        .text_size(px(11.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(muted)
                        .child(tr("Outline"))
                        .child(close),
                )
                .child(
                    div()
                        .id("outline-rows")
                        // Up and Down walk them too.
                        .key_context(keys::ITEMS)
                        .flex()
                        .flex_col()
                        .overflow_y_scroll()
                        .children(rows)
                        .when(empty, |list| {
                            list.child(
                                div()
                                    .px(px(8.))
                                    .py(px(4.))
                                    .text_size(px(12.))
                                    .text_color(muted)
                                    .child(tr("No headings yet. Type # to start one.")),
                            )
                        }),
                )
                .into_any_element(),
        )
    }
}
