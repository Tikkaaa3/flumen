//! The notes bar's hover card: when the pointer rests on a tree row, a small
//! card beside the row with what the row can't show. A note's has its
//! name, its kind and folder, its tags as the bar's tag chips, a line or
//! two of its text when its document is read, and when it was last edited.
//! A folder's has its path and how many notes it holds. The card is a
//! tooltip, so it waits a moment, goes when the pointer leaves or the list
//! scrolls, and takes no clicks; a row being renamed or dragged has none.

use std::cell::Cell;
use std::rc::Rc;

use flumen_model::{Document, Layout, TagColor, Timestamp};
use gpui::{
    Bounds, Context, Pixels, Render, SharedString, StatefulInteractiveElement, Window, div,
    prelude::*, px,
};

use crate::theme::Theme;

/// How wide the card is. A tooltip is laid out at its narrowest, so its
/// text needs a fixed width to wrap at.
const WIDE: f32 = 260.;
/// The most characters of a note's text the card shows.
const PREVIEW: usize = 160;
/// How far right of its row the card sits.
const GAP: f32 = 8.;

#[derive(Clone)]
pub(super) struct HoverCard {
    pub title: SharedString,
    /// The kind and folder, as "Page · Trips / Lisbon".
    pub place: String,
    pub tags: Vec<(SharedString, TagColor)>,
    pub preview: Option<String>,
    /// When it was last edited, or how many notes a folder holds.
    pub foot: Option<String>,
    /// How far right of the pointer and how far down the card's corner
    /// sits, so the card is beside its row, its top at the row's top.
    shift: (f32, f32),
}

impl HoverCard {
    pub fn new(title: SharedString, place: String) -> Self {
        Self {
            title,
            place,
            tags: Vec::new(),
            preview: None,
            foot: None,
            shift: (0., 0.),
        }
    }

    /// Gives `row` this card, beside it once the pointer rests on it.
    pub fn on<E>(self, row: E) -> E
    where
        E: StatefulInteractiveElement + ParentElement,
    {
        let bounds: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::new(Cell::new(None));
        let measured = bounds.clone();
        row.child(
            gpui::canvas(move |at, _, _| measured.set(Some(at)), |_, _, _, _| {})
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
        )
        .tooltip(move |window, cx| {
            let mouse = window.mouse_position();
            let shift = bounds.get().map_or((14., 10.), |at| {
                (
                    f32::from(at.right() - mouse.x) + GAP,
                    f32::from(at.top() - mouse.y),
                )
            });
            let card = HoverCard {
                shift,
                ..self.clone()
            };
            cx.new(|_| card).into()
        })
    }
}

impl Render for HoverCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A drag passes over rows; the card stays out of its way.
        if cx.has_active_drag() {
            return div().into_any_element();
        }
        let theme = cx.global::<Theme>();
        let (right, down) = self.shift;
        // The design's hover card: the raised step with a 10 px corner and
        // the Dock's shadow, its name, kind and place, tags, a preview and
        // when it was edited.
        let card = div()
            .w(px(WIDE))
            .px(px(12.))
            .py(px(11.))
            .rounded(px(crate::ui::R_POP))
            .bg(theme.raised)
            .shadow(theme.shadow(2))
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(px(crate::ui::TEXT))
                    .line_height(gpui::relative(1.35))
                    .font_weight(crate::ui::SEMIBOLD)
                    .text_color(theme.ink)
                    .child(self.title.clone()),
            )
            .child(
                div()
                    .mt(px(3.))
                    .text_size(px(crate::ui::TEXT_XS))
                    .text_color(theme.ink_3)
                    .child(self.place.clone()),
            )
            .when(!self.tags.is_empty(), |card| {
                // Rows of three chips, not a wrapping row, which a tooltip
                // would lay out at its narrowest.
                card.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(4.))
                        .mt(px(7.))
                        .children(self.tags.chunks(3).map(|line| {
                            div()
                                .flex()
                                .gap(px(4.))
                                .children(line.iter().map(|(name, color)| {
                                    crate::ui::tag_chip(name.clone(), theme.tag_dot(*color), theme)
                                        .max_w(px(80.))
                                        .overflow_hidden()
                                }))
                        })),
                )
            })
            .children(self.preview.clone().map(|text| {
                div()
                    .mt(px(8.))
                    .text_size(px(crate::ui::TEXT_SM))
                    .line_height(px(17.))
                    .text_color(theme.ink_2)
                    .line_clamp(2)
                    .child(text)
            }))
            .children(self.foot.clone().map(|foot| {
                div()
                    .mt(px(6.))
                    .text_size(px(crate::ui::TEXT_XS))
                    .text_color(theme.ink_3)
                    .child(foot)
            }));
        div()
            .pl(px(right.max(0.)))
            .mt(px(down.min(0.)))
            .child(card)
            .into_any_element()
    }
}

/// A line or two of a note page's text past its first line, which its
/// name may be, from its document while it is read. `None` for other
/// kinds, an unread document, or a page with no more text.
pub(super) fn preview(document: Option<&Document>, title: &str) -> Option<String> {
    let document = document.filter(|document| document.layout() == Layout::Pages)?;
    let mut text = String::new();
    for (block, _) in document.iter() {
        if block.kind().is_lone() || !block.has_text() {
            continue;
        }
        let line = block
            .text()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if line.is_empty() || (text.is_empty() && line == title.trim()) {
            continue;
        }
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&line);
        if text.chars().count() >= PREVIEW {
            break;
        }
    }
    match text.char_indices().nth(PREVIEW) {
        Some((at, _)) => Some(format!("{}\u{2026}", text[..at].trim_end())),
        None => (!text.is_empty()).then_some(text),
    }
}

/// "Edited today 14:05", "Edited yesterday 9:30", or "Edited Mon 3 Nov".
pub(super) fn edited(at: Timestamp, now: Timestamp) -> String {
    let local = crate::platform::local_time(at);
    let today = crate::platform::local_day(now);
    let time = format!("{:02}:{:02}", local.hour, local.minute);
    match today.days() - local.day.days() {
        0 => trf!("Edited today {time}", time = time),
        1 => trf!("Edited yesterday {time}", time = time),
        _ => trf!(
            "Edited {when}",
            when = crate::tabs::history::version_label(at, now)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edited_reads_as_a_phrase() {
        let now = Timestamp::from_millis(1_765_000_000_000);
        assert!(edited(now, now).starts_with("Edited today "));
    }
}
