//! Callouts in the editor: their colours and icons, the chevron that folds
//! a callout's body away and opens it, the menu of looks, and what a
//! screen reader reads. The fold and the look are part of the block, so a
//! press is an undo step and is saved.
//!
//! The menu of looks opens from the toolbar's Callout button, for the caret
//! or the selection, and from a callout's icon or `Shift+F10` in it, for
//! that callout. It lists the five looks with the one in use checked, and
//! on a callout also hides or shows its body and turns it back into text.
//! It takes the keys while open, so the arrows walk it, `Enter` picks, and
//! `Esc` closes it.

use crate::i18n::{tr, trc};
use std::cell::Cell;
use std::rc::Rc;

use flumen_model::{
    Block, BlockId, BlockKind, Callout, CalloutLook, Document, Edit, Point as Caret, Selected,
    Selection, TagColor, TextRange, callout_parts,
};
use gpui::{
    Anchor, AnyElement, App, Bounds, Context, FocusHandle, Hsla, KeyDownEvent, Pixels, Point,
    Window, div, point, prelude::*, px, size,
};

use super::DocumentEditor;
use super::icons::{self, Glyph};
use super::line_control::{Control, LineControl};
use super::surface::{Frame, PageRect, Text, ViewMap};
use crate::context_menu::{MenuRow, menu_at};
use crate::theme::Theme;

/// Around the icon, the room its press and its hover tint take.
pub const ICON_PAD: Pixels = px(3.);
/// Between the menu and what it opens from.
const MENU_GAP: Pixels = px(6.);

/// The menu of looks and where it opens from.
pub(super) struct Looks {
    menu: Option<LookMenu>,
    /// The keys of each row: the five looks, then hiding the body, then
    /// back to text. The menu opens with them on the look in use.
    keys: [FocusHandle; 7],
    /// The toolbar's Callout button in the last frame, in window pixels,
    /// which the toolbar sets as it paints.
    pub(super) button: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Looks {
    pub(super) fn new(cx: &mut App) -> Looks {
        Looks {
            menu: None,
            keys: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            button: Rc::default(),
        }
    }

    /// Whether the menu is open, which keeps a callout's hints showing
    /// while the menu has the keys.
    pub(super) fn open(&self) -> bool {
        self.menu.is_some()
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct LookMenu {
    /// In window pixels, with the menu's `anchor` corner there.
    at: Point<Pixels>,
    anchor: Anchor,
    /// The callout whose icon or `Shift+F10` opened it. `None` from the
    /// toolbar, which acts on the caret or the selection.
    block: Option<BlockId>,
}

/// A callout's icon before its title `row`, on screen, with the room its
/// press takes.
fn icon_bounds(
    frame: &Frame,
    block: usize,
    row: Bounds<Pixels>,
    view: &ViewMap,
) -> Option<Bounds<Pixels>> {
    let scale = frame.layout(block)?.style.scale;
    let side = ICON * scale;
    let icon = Bounds::new(
        point(
            row.origin.x + ICON_X * scale,
            row.origin.y + (row.size.height - side) / 2.,
        ),
        size(side, side),
    );
    Some(view.to_screen(PageRect(icon)).dilate(ICON_PAD))
}

/// Each row's probe: the five looks in `CalloutLook::ALL` order.
const LOOK_PROBES: [&str; 5] = [
    "callout-look-note",
    "callout-look-tip",
    "callout-look-warning",
    "callout-look-danger",
    "callout-look-question",
];

/// The callout every block in `range` is, when they are all callouts of
/// one look. Images and dividers between are skipped, as a kind change
/// skips them.
fn shared_callout(doc: &Document, range: TextRange) -> Option<Callout> {
    let first = doc.index_of(range.start().block)?;
    let last = doc.index_of(range.end().block)?;
    let mut kinds = (first..=last)
        .filter_map(|ix| doc.get(ix).map(Block::kind))
        .filter(|kind| {
            !matches!(
                kind,
                BlockKind::Image { .. }
                    | BlockKind::Divider
                    | BlockKind::NoteCard { .. }
                    | BlockKind::LinkCard
            )
        });
    let callout = kinds.next()?.callout()?;
    kinds
        .all(|kind| {
            kind.callout()
                .is_some_and(|other| other.look == callout.look)
        })
        .then_some(callout)
}

/// The kind a pick gives a block that is `now`: a callout of `look`, which
/// keeps a callout's fold, or text for `None`.
fn picked_kind(look: Option<CalloutLook>, now: Option<Callout>) -> BlockKind {
    match look {
        Some(look) => BlockKind::Callout(
            Callout::new(look).with_folded(now.is_some_and(|callout| callout.folded)),
        ),
        None => BlockKind::Paragraph,
    }
}

/// The chevron, in screen pixels, so it reads the same at every zoom.
const CHEVRON: Pixels = px(20.);
/// From the chevron to its band's right edge.
const CHEVRON_INSET: Pixels = px(5.);
/// The icon before a title, in page units at the normal text size.
pub const ICON: Pixels = px(16.);
/// From the band's left edge to the icon.
pub const ICON_X: Pixels = px(13.);

/// The tag colour each look borrows: its band is the chip's calm fill and
/// its icon the chip's text, which keep 4.5:1 in both palettes.
fn tag(look: CalloutLook) -> TagColor {
    match look {
        CalloutLook::Note => TagColor::Blue,
        CalloutLook::Tip => TagColor::Green,
        CalloutLook::Warning => TagColor::Orange,
        CalloutLook::Danger => TagColor::Red,
        CalloutLook::Question => TagColor::Purple,
    }
}

/// A look's band and its icon's colour.
pub fn colors(look: CalloutLook, theme: &Theme) -> (Hsla, Hsla) {
    theme.tag(tag(look))
}

pub fn glyph(look: CalloutLook) -> Glyph {
    match look {
        CalloutLook::Note => icons::CALLOUT_NOTE,
        CalloutLook::Tip => icons::CALLOUT_TIP,
        CalloutLook::Warning => icons::CALLOUT_WARNING,
        CalloutLook::Danger => icons::CALLOUT_DANGER,
        CalloutLook::Question => icons::CALLOUT_QUESTION,
    }
}

/// The icon before a callout's title: its look's, or a check for one a
/// file names `success`, `check`, or `done`, as an answer often is. Its
/// colour stays its look's.
pub fn icon(callout: Callout) -> Glyph {
    let word = callout.type_name().to_ascii_lowercase();
    match word.as_str() {
        "success" | "check" | "done" => icons::CALLOUT_CHECK,
        _ => glyph(callout.look),
    }
}

/// What a screen reader reads for a callout: its look, whether it is
/// folded, its title, and an open one's body.
pub fn spoken(callout: Callout, text: &str) -> String {
    let (title, body) = callout_parts(text);
    let title = &text[title.start as usize..title.end as usize];
    let title = if title.trim().is_empty() {
        callout.default_title()
    } else {
        title.to_owned()
    };
    let look = look_name(callout.look);
    match (callout.folded, body) {
        (true, Some(_)) => trf!(
            "{look} callout, folded: {title}",
            look = look,
            title = title
        ),
        (_, Some(body)) => trf!(
            "{look} callout: {title}\n{body}",
            look = look,
            title = title,
            body = &text[body.start as usize..body.end as usize]
        ),
        (_, None) => trf!("{look} callout: {title}", look = look, title = title),
    }
}

impl DocumentEditor {
    /// The chevron at the right of each callout title in view: always on
    /// a folded one, so its hidden body shows it is there, and on an open
    /// one while the pointer is on it or the caret in it. None in draw
    /// mode or too far out to read.
    pub(super) fn fold_controls(&self, frame: &Frame, cx: &App) -> Vec<LineControl> {
        if self.draw.is_some()
            || (self.canvas.is_some() && Text::on_canvas(&self.view) == Text::Bars)
        {
            return vec![];
        }
        let doc = self.document(cx);
        let caret = self.selection.map(|selection| selection.head.block);
        let pointer = self.pointer.map(|at| self.view.to_page(at));
        let mut controls = vec![];
        for (block, panel, row) in frame.callout_titles(&self.view) {
            let id = frame.id(block);
            let Some(callout) = doc.block(id).and_then(|b| b.kind().callout()) else {
                continue;
            };
            let pointed = pointer.is_some_and(|at| panel.contains(at));
            if !(callout.folded || pointed || caret == Some(id)) {
                continue;
            }
            let panel = self.view.to_screen(panel);
            let row = self.view.to_screen(row);
            let bounds = Bounds::new(
                point(
                    panel.right() - CHEVRON_INSET - CHEVRON,
                    row.center().y - CHEVRON / 2.,
                ),
                size(CHEVRON, CHEVRON),
            );
            controls.push(LineControl {
                block,
                id,
                kind: Control::Fold {
                    folded: callout.folded,
                },
                bounds,
                hovered: self.pointer.is_some_and(|at| bounds.contains(&at)),
                pinned: false,
            });
        }
        controls
    }

    /// The chevron, or Hide body and Show body in the menu of looks: folds
    /// the callout or opens it, as one undo step.
    pub(super) fn toggle_fold(
        &mut self,
        block: BlockId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.begin_input();
        let edit = Edit::ToggleFold { block };
        match self.selection {
            Some(_) => {
                self.apply(|_, _| Some(edit), window, cx);
            }
            None => {
                self.commit(Selected::Nothing, edit, window, cx);
            }
        }
        cx.notify();
    }

    /// Opens a folded callout when `at` is in the body it hides, so a find
    /// hit there shows. Whether it opened one.
    pub(super) fn open_fold_at(
        &mut self,
        at: Caret,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let hidden = self
            .document(cx)
            .block(at.block)
            .is_some_and(|block| hides(block, at.offset));
        if hidden {
            self.toggle_fold(at.block, window, cx);
        }
        hidden
    }
}

/// What the menu of looks acts on.
struct Target {
    /// The blocks a pick changes. `None` on a note space before a box is
    /// made, where a pick gives the kind the next box starts with.
    range: Option<TextRange>,
    /// The callout they all are, whose look the menu checks.
    now: Option<Callout>,
    /// The one callout it is, with whether it has a body to hide or show.
    one: Option<(BlockId, bool)>,
}

impl DocumentEditor {
    /// The icon before each callout title in view, which opens the menu of
    /// looks for that callout. None in draw mode or too far out to read.
    pub(super) fn look_controls(&self, frame: &Frame, cx: &App) -> Vec<LineControl> {
        if self.draw.is_some()
            || (self.canvas.is_some() && Text::on_canvas(&self.view) == Text::Bars)
        {
            return vec![];
        }
        let doc = self.document(cx);
        let open = self.looks.menu.and_then(|menu| menu.block);
        frame
            .callout_titles(&self.view)
            .into_iter()
            .filter_map(|(block, _, PageRect(row))| {
                let id = frame.id(block);
                let callout = doc.block(id)?.kind().callout()?;
                let bounds = icon_bounds(frame, block, row, &self.view)?;
                Some(LineControl {
                    block,
                    id,
                    kind: Control::Look(callout),
                    bounds,
                    hovered: self.pointer.is_some_and(|at| bounds.contains(&at)),
                    pinned: open == Some(id),
                })
            })
            .collect()
    }

    /// Where the menu of callout `id`'s looks goes: under its icon as the
    /// view is now, its scroll read now as the note's name reads it, or
    /// `None` once the icon is out of view.
    fn look_menu_at(&self, id: BlockId) -> Option<Point<Pixels>> {
        let frame = self.frame.as_ref()?;
        let view = match self.canvas {
            Some(_) => self.view,
            None => self.view.at(frame.resolve(self.scroll)?),
        };
        let block = frame.index_of(id)?;
        let (_, _, PageRect(row)) = frame
            .callout_titles(&view)
            .into_iter()
            .find(|(at, _, _)| *at == block)?;
        let bounds = icon_bounds(frame, block, row, &view)?;
        let shown = view.viewport();
        (bounds.bottom() > shown.top() && bounds.top() < shown.bottom())
            .then(|| point(bounds.left(), bounds.bottom() + MENU_GAP))
    }

    /// A press on a callout's icon, or `Shift+F10` in the callout, opens
    /// the menu of looks under the icon, or closes it when it was open
    /// from there.
    pub(super) fn press_look(
        &mut self,
        control: &LineControl,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if control.pinned {
            self.close_looks(window, cx);
            return;
        }
        let menu = LookMenu {
            at: point(control.bounds.left(), control.bounds.bottom() + MENU_GAP),
            anchor: Anchor::TopLeft,
            block: Some(control.id),
        };
        self.open_looks(menu, window, cx);
    }

    /// The toolbar's Callout button: the menu of looks for the caret or the
    /// selection, above the button in the Dock and below it on the Ribbon.
    pub(super) fn open_bar_looks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let button = self
            .looks
            .button
            .get()
            .unwrap_or_else(|| Bounds::new(window.mouse_position(), size(px(0.), px(0.))));
        let menu = match crate::theme::ribbon() {
            true => LookMenu {
                at: point(button.left(), button.bottom() + MENU_GAP),
                anchor: Anchor::TopLeft,
                block: None,
            },
            false => LookMenu {
                at: point(button.left(), button.top() - MENU_GAP),
                anchor: Anchor::BottomLeft,
                block: None,
            },
        };
        self.open_looks(menu, window, cx);
    }

    /// Opens `menu` with the keys on the look in use, or on the first.
    fn open_looks(&mut self, menu: LookMenu, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.looks_target(menu.block, cx) else {
            return;
        };
        self.layer_menu = None;
        self.looks.menu = Some(menu);
        let row = target
            .now
            .and_then(|now| CalloutLook::ALL.iter().position(|look| *look == now.look))
            .unwrap_or(0);
        window.focus(&self.looks.keys[row], cx);
        cx.notify();
    }

    /// Closes the menu of looks and gives the keys back to the page.
    fn close_looks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.looks.menu = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// What the menu opened for `block` acts on: that callout, or with no
    /// block the caret or the selection. `None` once there is nothing.
    fn looks_target(&self, block: Option<BlockId>, cx: &App) -> Option<Target> {
        let doc = self.document(cx);
        let one = |id: BlockId| {
            let block = doc.block(id)?;
            let callout = block.kind().callout()?;
            Some((id, callout.folded || block.text().contains('\n')))
        };
        match (block, self.selection) {
            (Some(id), _) => {
                let start = Caret {
                    block: id,
                    offset: 0,
                };
                Some(Target {
                    range: Some(doc.range(start, start)?),
                    now: Some(doc.block(id)?.kind().callout()?),
                    one: one(id),
                })
            }
            (None, Some(at)) => {
                let range = doc.range(at.anchor, at.head)?;
                let single = range.start().block == range.end().block;
                Some(Target {
                    range: Some(range),
                    now: shared_callout(doc, range),
                    one: single.then(|| one(range.start().block)).flatten(),
                })
            }
            (None, None) if self.can_preset_canvas_text() => Some(Target {
                range: None,
                now: self.pending_kind.callout(),
                one: None,
            }),
            (None, None) => None,
        }
    }

    /// Gives what the menu opened for `block` acts on `look`, or text for
    /// `None`, as one undo step, and the keys back to the page. The look in
    /// use changes nothing. A caret outside the callout moves to its start
    /// first, so the change lands where the person was looking.
    fn pick_look(
        &mut self,
        block: Option<BlockId>,
        look: Option<CalloutLook>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        cx.notify();
        if self.marked.is_some() {
            return;
        }
        let Some(target) = self.looks_target(block, cx) else {
            return;
        };
        if look.is_some() && target.now.map(|now| now.look) == look {
            return;
        }
        let kind = picked_kind(look, target.now);
        let Some(range) = target.range else {
            self.pending_kind = kind;
            return;
        };
        self.begin_input();
        let Some(id) = block else {
            self.apply(
                |doc, at| {
                    Some(Edit::SetKind {
                        range: doc.range(at.anchor, at.head)?,
                        kind,
                    })
                },
                window,
                cx,
            );
            return;
        };
        let start = Caret {
            block: id,
            offset: 0,
        };
        let at = match self
            .selection
            .filter(|s| s.head.block == id && s.anchor.block == id)
        {
            Some(selection) => selection,
            None => {
                self.place_caret(start, window, cx);
                Selection::caret(start)
            }
        };
        self.commit(
            Selected::Text(at),
            Edit::SetKind { range, kind },
            window,
            cx,
        );
    }

    /// The open menu of looks: the five, the one in use checked, and on a
    /// callout hiding or showing its body and back to text. A menu whose
    /// callout went closes, and keys a press outside left on a closed
    /// menu's row go back to the page.
    pub(super) fn look_menu(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let target = self
            .looks
            .menu
            .and_then(|menu| Some((menu, self.looks_target(menu.block, cx)?)));
        // A menu from a callout's icon stays under the icon as the page
        // scrolls, and closes once the icon is out of view.
        let target = target.and_then(|(mut menu, target)| {
            if let Some(id) = menu.block {
                menu.at = self.look_menu_at(id)?;
                self.looks.menu = Some(menu);
            }
            Some((menu, target))
        });
        let Some((menu, target)) = target else {
            self.looks.menu = None;
            if self.looks.keys.iter().any(|keys| keys.is_focused(window)) {
                window.focus(&self.focus, cx);
            }
            return None;
        };
        let block = menu.block;
        let mut rows: Vec<MenuRow<Self>> = CalloutLook::ALL
            .into_iter()
            .zip(LOOK_PROBES)
            .zip(self.looks.keys.iter())
            .map(|((look, probe), keys)| {
                let (_, ink) = colors(look, theme);
                MenuRow::new(probe, look_name(look), move |e: &mut Self, w, cx| {
                    e.pick_look(block, Some(look), w, cx)
                })
                .lead(icons::icon(glyph(look), 16., ink))
                .checked(target.now.is_some_and(|now| now.look == look))
                .focus(keys.clone())
            })
            .collect();
        if let Some((id, true)) = target.one {
            let folded = target.now.is_some_and(|now| now.folded);
            let (name, chevron) = match folded {
                true => (tr("Show body"), icons::CHEVRON_RIGHT),
                false => (tr("Hide body"), icons::CHEVRON_DOWN),
            };
            rows.push(
                MenuRow::new("callout-menu-fold", name, move |e: &mut Self, w, cx| {
                    w.focus(&e.focus, cx);
                    e.toggle_fold(id, w, cx)
                })
                .lead(icons::icon(chevron, 16., theme.muted))
                .focus(self.looks.keys[5].clone())
                .rule(),
            );
        }
        if target.now.is_some() {
            let first = rows.len() == CalloutLook::ALL.len();
            let row = MenuRow::new(
                "callout-to-text",
                tr("Back to text"),
                move |e: &mut Self, w, cx| e.pick_look(block, None, w, cx),
            )
            .lead(icons::icon(icons::PARAGRAPH, 16., theme.muted))
            .focus(self.looks.keys[6].clone());
            rows.push(if first { row.rule() } else { row });
        }
        let list = menu_at(
            "callout-menu",
            tr("Callout look"),
            menu.at,
            menu.anchor,
            rows,
            theme,
            |editor, _| editor.looks.menu = None,
            cx,
        );
        // The menu has the keys, outside the editor's own key context.
        Some(
            div()
                .on_key_down(cx.listener(|editor, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        editor.close_looks(window, cx);
                    }
                }))
                .child(list)
                .into_any_element(),
        )
    }
}

/// Whether `offset` is in the body a folded callout hides.
pub fn hides(block: &Block, offset: u32) -> bool {
    block.kind().callout().is_some_and(|callout| callout.folded)
        && offset > callout_parts(block.text()).0.end
}

/// A callout look's name in the language in use. "Note" has a context:
/// a callout's "Note" is a remark, not a note the person writes.
fn look_name(look: CalloutLook) -> &'static str {
    match look {
        CalloutLook::Note => trc("callout", "Note"),
        other => tr(other.label()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pick_keeps_the_fold_drops_a_files_own_word_and_back_to_text_is_a_paragraph() {
        let success = Callout::of_type("success", true);
        assert_eq!(
            picked_kind(Some(CalloutLook::Danger), Some(success)),
            BlockKind::Callout(Callout::new(CalloutLook::Danger).with_folded(true))
        );
        assert_eq!(
            picked_kind(Some(CalloutLook::Note), None),
            BlockKind::Callout(Callout::new(CalloutLook::Note))
        );
        assert_eq!(picked_kind(None, Some(success)), BlockKind::Paragraph);
    }

    #[test]
    fn an_answer_word_shows_a_check_in_its_looks_colour() {
        for word in ["success", "check", "done", "Success", "DONE"] {
            let callout = Callout::of_type(word, true);
            assert_eq!(
                callout.look,
                CalloutLook::Tip,
                "{word} keeps the green look"
            );
            assert_eq!(icon(callout), icons::CALLOUT_CHECK, "{word}");
        }
        assert_eq!(icon(Callout::new(CalloutLook::Tip)), icons::CALLOUT_TIP);
        assert_eq!(icon(Callout::of_type("hint", false)), icons::CALLOUT_TIP);
        assert_eq!(
            icon(Callout::of_type("faq", false)),
            icons::CALLOUT_QUESTION
        );
    }

    #[test]
    fn the_menu_has_a_probe_and_a_row_of_keys_for_each_look() {
        assert_eq!(LOOK_PROBES.len(), CalloutLook::ALL.len());
        for (look, probe) in CalloutLook::ALL.into_iter().zip(LOOK_PROBES) {
            assert_eq!(probe, format!("callout-look-{}", look.key()));
        }
    }
}
