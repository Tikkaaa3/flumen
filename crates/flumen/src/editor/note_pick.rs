//! The note picker `[[` opens at the caret, on a note page or in a box on
//! a note space. What is typed after the `[[` stays in the text and
//! narrows the list; the arrows move the pick, `Enter` or a click puts a
//! link to the picked note in place of the `[[` and what follows it, and
//! `Esc` leaves the text as typed. The last row makes a note page with the
//! typed name and links to it.

use crate::i18n::tr;
use flumen_model::{Edit, LinkTarget, Space, SpaceId, link_title};
use gpui::{AnyElement, Context, Role, SharedString, Window, div, prelude::*, px};

use super::surface::{PagePoint, Spot};
use super::{Caret, DocumentEditor};
use crate::clock::Clock;
use crate::platform::UI_FONT;
use crate::replay::probe;
use crate::theme::Theme;

/// The most notes the picker lists at once.
const ROWS: usize = 8;
/// The most characters a query holds before the picker gives up on it.
const QUERY_MAX: usize = 120;

/// The open picker: where its `[[` starts, and the row picked.
pub struct NotePick {
    from: Caret,
    pick: usize,
}

/// A row of the picker.
#[derive(Clone, PartialEq, Debug)]
enum Row {
    Note {
        id: SpaceId,
        title: SharedString,
    },
    /// Make a note page with this name and link to it.
    Create(String),
}

/// A key the open picker takes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PickKey {
    Up,
    Down,
    Enter,
    Escape,
}

impl DocumentEditor {
    /// After typed text: opens the picker when the text before a caret now
    /// ends in `[[`, outside code and an image.
    pub(super) fn open_note_pick(&mut self, cx: &mut Context<Self>) {
        let Some(selection) = self.selection.filter(|s| s.is_caret()) else {
            return;
        };
        let at = selection.head;
        let doc = self.document(cx);
        let Some(block) = doc.block(at.block) else {
            return;
        };
        if block.kind().is_code() || block.kind().is_image() {
            return;
        }
        let before = &block.text()[..at.offset as usize];
        if !before.ends_with("[[") || before.ends_with("[[[") {
            return;
        }
        self.note_pick = Some(NotePick {
            from: Caret {
                block: at.block,
                offset: at.offset - 2,
            },
            pick: 0,
        });
        cx.notify();
    }

    /// What is typed after the `[[`, while the caret still follows it in
    /// its line: `None` once it left, or the `[[` went.
    fn note_query(&self, cx: &gpui::App) -> Option<String> {
        let pick = self.note_pick.as_ref()?;
        let selection = self.selection.filter(|s| s.is_caret())?;
        let at = selection.head;
        if at.block != pick.from.block || at.offset < pick.from.offset + 2 {
            return None;
        }
        let text = self.document(cx).block(at.block)?.text();
        let typed = text.get(pick.from.offset as usize..at.offset as usize)?;
        let query = typed.strip_prefix("[[")?;
        (!query.contains([']', '[']) && query.chars().count() <= QUERY_MAX)
            .then(|| query.to_owned())
    }

    /// Closes the picker once the caret left what it reads, after any edit
    /// or move.
    pub(super) fn follow_note_pick(&mut self, cx: &mut Context<Self>) {
        if self.note_pick.is_some() && self.note_query(cx).is_none() {
            self.note_pick = None;
            cx.notify();
        }
    }

    /// The rows for what is typed: the notes whose title or one of whose
    /// other names holds it, the one used last first, and then the row that
    /// makes one of that name.
    fn note_rows(&self, cx: &gpui::App) -> Vec<Row> {
        let Some(query) = self.note_query(cx) else {
            return vec![];
        };
        let name = query.trim();
        let lower = name.to_lowercase();
        let here = self.space;
        let library = self.library.read(cx);
        let mut rows: Vec<Row> = library
            .recent_where(ROWS, |space: &Space| {
                space.id() != here
                    && !space.is_inbox()
                    && (link_title(space).to_lowercase().contains(&lower)
                        || space
                            .names()
                            .iter()
                            .any(|name| name.as_str().to_lowercase().contains(&lower)))
            })
            .into_iter()
            .map(|space| Row::Note {
                id: space.id(),
                title: link_title(space).into(),
            })
            .collect();
        if !name.is_empty() && flumen_model::Title::parse(name).is_some() {
            rows.push(Row::Create(name.to_owned()));
        }
        rows
    }

    /// A key while the picker is open. True when the picker took it.
    pub(super) fn note_pick_key(
        &mut self,
        key: PickKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.note_pick.is_none() {
            return false;
        }
        let rows = self.note_rows(cx);
        if rows.is_empty() {
            self.note_pick = None;
            cx.notify();
            return key == PickKey::Escape;
        }
        let pick = self.note_pick.as_mut().expect("the picker is open");
        match key {
            PickKey::Up => pick.pick = pick.pick.saturating_sub(1),
            PickKey::Down => pick.pick = (pick.pick + 1).min(rows.len() - 1),
            PickKey::Escape => self.note_pick = None,
            PickKey::Enter => {
                let row = rows[pick.pick.min(rows.len() - 1)].clone();
                self.accept_note(row, window, cx);
            }
        }
        cx.notify();
        true
    }

    /// Puts a link to `row`'s note in place of the `[[` and what follows,
    /// making the note first for the last row.
    fn accept_note(&mut self, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pick) = self.note_pick.take() else {
            return;
        };
        let Some(selection) = self.selection else {
            return;
        };
        let now = Clock::now(cx);
        let (note, title) = match row {
            Row::Note { id, title } => (id, title.to_string()),
            Row::Create(name) => {
                let made = self.library.update(cx, |library, cx| {
                    let id = library.create_named_page(&name, now)?;
                    cx.notify();
                    Some((id, link_title(library.space(id)?)))
                });
                let Some(made) = made else {
                    return;
                };
                made
            }
        };
        self.begin_input();
        let (from, to) = (pick.from, selection.head);
        self.apply(
            move |doc, _| {
                Some(Edit::InsertLink {
                    range: doc.range(from, to)?,
                    text: title,
                    link: LinkTarget::Note(note),
                })
            },
            window,
            cx,
        );
    }

    /// The list under the `[[`, while the picker is open.
    pub(super) fn note_pick_list(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pick = self.note_pick.as_ref()?;
        let rows = self.note_rows(cx);
        if rows.is_empty() {
            return None;
        }
        let frame = self.frame.as_ref()?;
        let spot = Spot {
            block: frame.index_of(pick.from.block)?,
            offset: pick.from.offset,
        };
        let rect = frame.range_bounds(spot, None)?;
        let [x, y] = rect.origin().coords();
        let below = PagePoint::new(x, y + f32::from(rect.height()));
        let view = self.view.viewport();
        let at = self.view.to_window(below) - view.origin;
        let width = px(280.);
        let height = px(36. + 30. * rows.len() as f32);
        let room = (view.size.width - width - px(8.)).max(px(8.));
        let left = (at.x - px(8.)).clamp(px(8.), room);
        // Under the line, or over it when there is no room below, the
        // Dock's height counting as none.
        let top = match at.y + px(4.) + height > view.size.height - self.foot_room() {
            true => {
                let line = px(f32::from(rect.height()) * self.view.zoom());
                (at.y - line - height - px(4.)).max(px(8.))
            }
            false => at.y + px(4.),
        };
        let chosen = pick.pick.min(rows.len() - 1);
        let items = rows.into_iter().enumerate().map(|(k, row)| {
            let hover = theme.hover;
            let (label, create) = match &row {
                Row::Note { title, .. } => (title.clone(), false),
                Row::Create(name) => (
                    trf!("Create note \u{201c}{name}\u{201d}", name = name).into(),
                    true,
                ),
            };
            let picked = row.clone();
            div()
                .id(("note-pick", k))
                .role(Role::ListBoxOption)
                .aria_label(label.clone())
                .aria_selected(k == chosen)
                .relative()
                .flex()
                .items_center()
                .h(px(28.))
                .px(px(8.))
                .rounded(px(6.))
                .text_size(px(13.))
                .hover(move |s| s.bg(hover))
                .when(k == chosen, |item| item.bg(theme.selected))
                .when(create, |item| item.text_color(theme.link))
                .child(probe("note-pick-row", k))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .cursor_pointer()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |editor, _, window, cx| {
                        cx.stop_propagation();
                        editor.accept_note(picked.clone(), window, cx);
                    }),
                )
        });
        Some(
            div()
                .id("note-pick")
                .absolute()
                .left(left)
                .top(top)
                .w(width)
                .p(px(6.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .shadow_md()
                .occlude()
                .font_family(UI_FONT)
                .text_color(theme.text)
                .child(
                    div()
                        .px(px(8.))
                        .pb(px(2.))
                        .text_size(px(11.))
                        .text_color(theme.muted)
                        .child(tr("Link to a note")),
                )
                .children(items)
                .child(probe("note-pick", 0))
                .into_any_element(),
        )
    }
}
