//! Links on a note's text: the field `Ctrl+Shift+K` and the bar's Link
//! button open, a web address pasted over a selection, `Ctrl+click` to open
//! one, and the hand and the address shown while the pointer is on one.
//!
//! The field floats under the text it links. `Enter` keeps the address as
//! one undo step, `Esc` leaves things as they were, and on a link already
//! there it changes the address, or Remove takes the link off. With a caret
//! and no link, the address goes in as its own linked text.

use focus_model::{Document, Edit, LinkTarget, Selection, TextRange, WebUrl};
use gpui::{
    AnyElement, App, Context, Focusable, Pixels, Point, Subscription, Window, div, prelude::*, px,
};

use super::connect::text_button;
use super::surface::{Frame, PagePoint, Spot};
use super::{Caret, DocumentEditor};
use crate::platform::UI_FONT;
use crate::text_field::{Cancelled, Submitted, TextField};
use crate::theme::Theme;

/// The address being typed, and the text it links.
pub struct LinkEdit {
    /// The text the link covers: a selection, a link already there, or a
    /// caret where the address goes in as text.
    from: Caret,
    to: Caret,
    /// The text was a link when the field opened.
    existing: bool,
    field: gpui::Entity<TextField>,
    _events: [Subscription; 3],
}

/// The link under the pointer: its address, and where the pointer is in
/// the editor, for the tip that names it.
#[derive(Clone, PartialEq)]
pub struct HoverLink {
    pub url: String,
    pub at: Point<Pixels>,
}

const HINT: &str = "A web page, like example.com, or a mail address";

impl DocumentEditor {
    /// Whether the link field holds the keys.
    pub(super) fn writing_link(&self) -> bool {
        self.link_edit.is_some()
    }

    /// The text `Ctrl+Shift+K` links: the link the caret is in, a link that
    /// holds the whole selection, or the selection, with the address it has.
    fn link_target(&self, cx: &App) -> Option<(Caret, Caret, Option<String>)> {
        let selection = self.selection?;
        let doc = self.document(cx);
        let range = doc.range(selection.anchor, selection.head)?;
        let (start, end) = (range.start(), range.end());
        let block = doc.block(start.block)?;
        if block.kind().is_code() || block.kind().is_image() {
            return None;
        }
        let link = (start.block == end.block)
            .then(|| block.marks().link_around(start.offset))
            .flatten()
            .filter(|link| link.end >= end.offset && (range.is_empty() || start.offset < link.end));
        Some(match link {
            Some(link) => (
                Caret {
                    block: start.block,
                    offset: link.start,
                },
                Caret {
                    block: start.block,
                    offset: link.end,
                },
                Some(link.target.as_str().to_owned()),
            ),
            _ => (start, end, None),
        })
    }

    /// Opens the field for the link at the caret or over the selection.
    pub(super) fn open_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.marked.is_some() || self.caret_on_face(cx) {
            return;
        }
        let Some((from, to, url)) = self.link_target(cx) else {
            return;
        };
        let field = cx.new(|cx| {
            let mut field = TextField::new("Paste or type a web address", cx)
                .named("Link address")
                .compact();
            if let Some(url) = &url {
                field.set_text(url, cx);
                field.select_whole(cx);
            }
            field
        });
        let events = [
            cx.subscribe_in(&field, window, |editor, _, _: &Submitted, window, cx| {
                editor.close_link(true, window, cx)
            }),
            cx.subscribe_in(&field, window, |editor, _, _: &Cancelled, window, cx| {
                editor.close_link(false, window, cx)
            }),
            // Keys that moved on, such as to another note, leave the text
            // as it was.
            cx.on_blur(&field.focus_handle(cx), window, |editor, _, cx| {
                editor.link_edit = None;
                cx.notify();
            }),
        ];
        window.focus(&field.focus_handle(cx), cx);
        self.link_edit = Some(LinkEdit {
            from,
            to,
            existing: url.is_some(),
            field,
            _events: events,
        });
        cx.notify();
    }

    /// Closes the field. With `keep`, links the text to what the field
    /// says, or takes the link off when it says nothing. An address a link
    /// can't open keeps the field open.
    pub(super) fn close_link(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.link_edit.as_ref() else {
            return;
        };
        let typed = edit.field.read(cx).text().trim().to_owned();
        let url = WebUrl::from_typed(&typed);
        if keep && url.is_none() && !(typed.is_empty() && edit.existing) {
            return;
        }
        let edit = self.link_edit.take().expect("the field is open");
        window.focus(&self.focus, cx);
        if keep {
            self.link_text(edit.from, edit.to, url.map(LinkTarget::Web), &typed, window, cx);
        }
        cx.notify();
    }

    /// Takes the link off the text the field is for, and closes it.
    fn remove_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.link_edit.take() else {
            return;
        };
        window.focus(&self.focus, cx);
        self.link_text(edit.from, edit.to, None, "", window, cx);
        cx.notify();
    }

    /// Links `from..to` to `link`, or unlinks it with `None`. With nothing
    /// between them, the address goes in at the caret as linked text.
    pub(super) fn link_text(
        &mut self,
        from: Caret,
        to: Caret,
        link: Option<LinkTarget>,
        typed: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.begin_input();
        // At a caret the link's text is the address as it was given, so
        // `example.com` shows as written and opens over `https://`.
        let shown = typed.trim().to_owned();
        let selection = Selection {
            anchor: from,
            head: to,
        };
        self.selection = Some(selection);
        self.apply(
            move |doc, _| {
                let range = doc.range(from, to)?;
                match (range.is_empty(), link) {
                    (true, Some(link)) => Some(Edit::InsertLink {
                        range,
                        text: match shown.is_empty() {
                            true => link.as_str().to_owned(),
                            false => shown,
                        },
                        link,
                    }),
                    (true, None) => None,
                    (false, link) => Some(Edit::SetLink { range, link }),
                }
            },
            window,
            cx,
        )
    }

    /// A paste of one web address: over a selection it links the selection,
    /// and at a caret it goes in as linked text. False leaves the paste to
    /// the rest.
    pub(super) fn paste_link(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // A card showing its face takes no paste, as typing into it doesn't.
        if self.caret_on_face(cx) {
            return false;
        }
        if text.trim().contains(char::is_whitespace) {
            return false;
        }
        let Some(selection) = self.selection else {
            return false;
        };
        let doc = self.document(cx);
        let Some(range) = doc.range(selection.anchor, selection.head) else {
            return false;
        };
        // Over a selection a paste asks for a link, so `example.com` will
        // do; at a caret it must look like an address, so `notes.txt`
        // stays text.
        let url = match range.is_empty() {
            true => WebUrl::in_text(text),
            false => WebUrl::from_typed(text),
        };
        let Some(url) = url else {
            return false;
        };
        let code = doc
            .block(range.start().block)
            .is_none_or(|b| b.kind().is_code() || b.kind().is_image());
        if code || range.start().block != range.end().block && !range.is_empty() && !one_box(doc, range) {
            return false;
        }
        self.link_text(range.start(), range.end(), Some(LinkTarget::Web(url)), text, window, cx)
    }

    /// The field under the text it links, while it is open.
    pub(super) fn link_field(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let edit = self.link_edit.as_ref()?;
        let frame = self.frame.as_ref()?;
        let spot = Spot {
            block: frame.index_of(edit.from.block)?,
            offset: edit.from.offset,
        };
        let rect = frame.range_bounds(spot, None)?;
        let [x, y] = rect.origin().coords();
        let below = PagePoint::new(x, y + f32::from(rect.height()));
        let view = self.view.viewport();
        let at = self.view.to_window(below) - view.origin;
        let width = px(300.);
        let room = (view.size.width - width - px(8.)).max(px(8.));
        let left = (at.x - px(12.)).clamp(px(8.), room);
        let top = (at.y + px(6.)).min(view.size.height - px(76.)).max(px(8.));
        let remove = edit.existing.then(|| {
            text_button("link-remove", 0, "Remove", "Remove link", false, theme)
                .cursor_pointer()
                .on_click(cx.listener(|editor, _, window, cx| editor.remove_link(window, cx)))
        });
        Some(
            div()
                .id("link-field")
                .absolute()
                .left(left)
                .top(top)
                .w(width)
                .p(px(6.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.raised)
                .shadow_sm()
                .occlude()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().flex_1().child(edit.field.clone()))
                        .children(remove),
                )
                .child(
                    div()
                        .px(px(4.))
                        .font_family(UI_FONT)
                        .text_size(px(11.))
                        .text_color(theme.muted)
                        .child(HINT),
                )
                .child(crate::replay::probe("link-field", 0))
                .into_any_element(),
        )
    }

    /// The link under `at` in the editor's window, when the pointer is on
    /// its text, with the address it opens.
    pub(super) fn link_at(&self, frame: &Frame, at: PagePoint, cx: &App) -> Option<String> {
        let (spot, _) = frame.hit(at)?;
        let block = self.document(cx).block(frame.id(spot.block))?;
        let link = block
            .marks()
            .link_at(spot.offset)
            .or_else(|| block.marks().link_at(spot.offset.checked_sub(1)?))?;
        frame
            .covers(at, spot.block, link.range())
            .then(|| link.target.as_str().to_owned())
    }

    /// `Ctrl+click` on a link opens it. True when the press was one.
    pub(super) fn press_link(&mut self, at: PagePoint, ctrl: bool, cx: &mut Context<Self>) -> bool {
        if !ctrl || self.draw.is_some() {
            return false;
        }
        let Some(frame) = self.frame.clone() else {
            return false;
        };
        let Some(url) = self.link_at(&frame, at, cx) else {
            return false;
        };
        if let Some(url) = WebUrl::parse(&url) {
            open(&url, cx);
        }
        true
    }

    /// Follows the pointer over links: the tip with the address while it is
    /// on one, gone once it leaves.
    pub(super) fn hover_links(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let hover = self.frame.clone().and_then(|frame| {
            let url = self.link_at(&frame, self.view.to_page(position), cx)?;
            Some(HoverLink {
                url,
                at: position - self.view.viewport().origin,
            })
        });
        let changed = match (&self.hover_link, &hover) {
            (Some(a), Some(b)) => a.url != b.url,
            (None, None) => false,
            _ => true,
        };
        self.hover_link = hover.filter(|_| self.draw.is_none());
        if changed {
            cx.notify();
        }
    }

    /// The tip that names the link under the pointer, and says how to open
    /// it.
    pub(super) fn link_tip(&self, theme: &Theme) -> Option<AnyElement> {
        let hover = self.hover_link.as_ref().filter(|_| self.link_edit.is_none())?;
        let shown: String = match hover.url.chars().count() > 80 {
            true => hover.url.chars().take(79).chain(Some('\u{2026}')).collect(),
            false => hover.url.clone(),
        };
        Some(
            div()
                .absolute()
                .left(hover.at.x + px(12.))
                .top(hover.at.y + px(18.))
                .max_w(px(420.))
                .px(px(8.))
                .py(px(4.))
                .rounded(px(6.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.raised)
                .shadow_sm()
                .font_family(UI_FONT)
                .text_size(px(12.))
                .text_color(theme.text)
                .child(shown)
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.muted)
                        .child("Ctrl+click to open"),
                )
                .child(crate::replay::probe("link-tip", 0))
                .into_any_element(),
        )
    }

    /// Whether the pointer shows a hand: `Ctrl` held over a link.
    pub(super) fn link_cursor(&self, window: &Window) -> Option<gpui::CursorStyle> {
        (self.hover_link.is_some() && window.modifiers().control && self.draw.is_none())
            .then_some(gpui::CursorStyle::PointingHand)
    }
}

/// Whether both ends of `range` are in one box, or on Pages.
fn one_box(doc: &Document, range: TextRange) -> bool {
    let textbox = |id| doc.block(id).map(|b| b.textbox());
    textbox(range.start().block) == textbox(range.end().block)
}

/// Opens `url` in the default browser or mail app. A replay prints it
/// instead.
fn open(url: &WebUrl, cx: &App) {
    if crate::replay::probing(cx) {
        println!("link-open url={}", url.as_str());
        return;
    }
    if let Err(error) = crate::platform::open_link(url) {
        eprintln!("focus: opening a link failed: {error}");
    }
}
