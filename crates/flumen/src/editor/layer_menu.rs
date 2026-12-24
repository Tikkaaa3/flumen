//! The editor's right-click menu, built on the app's one context menu.
//! On text or a selection it offers Cut, Copy, Paste, and Select all. On
//! an image it offers Copy image, Save image as..., Alt text, and Delete.
//! On a note space's pick it offers where the pick sits among the note's
//! boxes and drawings, which share one paint order, then Cut, Copy, Paste,
//! Duplicate, Frame selection, and Delete. On empty canvas it offers
//! Paste, there. A line let go on empty canvas offers what it can make there,
//! joined.

use crate::i18n::{trc, tx};
use flumen_model::{Block, BlockId, BlockKind, Edit, LayerItem, Point as Caret, Reorder, TagColor};
use gpui::{AnyElement, Context, MouseDownEvent, Pixels, Point, Window};

use super::layout::Affinity;
use super::motion::{Dir, Unit};
use super::{
    BringToFront, Copy, Cut, Delete, DocumentEditor, FitAll, LockPick, Paste, SelectAll,
    SendToBack, ToggleDraw, ToggleGrid, ZoomToPick,
};
use crate::context_menu::{MenuRow, Swatch, menu};
use crate::images::Images;
use crate::key_sheet::{PAGE, PICKED_BOX, SPACE, boxed};
use crate::replay;
use crate::theme::Theme;

/// The open right-click menu: where it opened and what it offers.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct EditorMenu {
    pub at: Point<Pixels>,
    pub kind: MenuKind,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum MenuKind {
    /// The caret or the selection, which the press left where it was.
    Text,
    /// An image: a Pages image under the caret, or a note space's image
    /// box picked alone.
    Image(BlockId),
    /// What is picked on a note space.
    Items,
    /// Empty canvas, where a paste lands.
    Paste,
    /// A locked object on a note space, which a right press reaches
    /// without picking it.
    Locked(LayerItem),
    /// A line let go on empty canvas: what it can make there, joined.
    Joined(super::joined::LooseEnd),
    /// A table's column, row, or whole, picked by its grip.
    Table {
        block: BlockId,
        part: super::table_grips::Part,
    },
}

impl DocumentEditor {
    /// `Shift+F10` or the menu key on a canvas pick with no caret opens the
    /// pick's menu beside it. False when there is nothing picked.
    pub(super) fn open_layer_menu_by_keys(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.canvas.is_none() || self.selection.is_some() {
            return false;
        }
        let Some(picked) = self.pick_now() else {
            return false;
        };
        let frame = self.fresh_frame(window, cx);
        let Some(bounds) = self.pick_bounds(&frame, &picked, [0., 0.], cx) else {
            return false;
        };
        let corner = self.view.to_screen(bounds);
        let at = gpui::point(corner.right(), corner.top());
        let kind = match self.picked_image_block(cx) {
            Some(block) => MenuKind::Image(block),
            None => MenuKind::Items,
        };
        self.layer_menu = Some(EditorMenu { at, kind });
        cx.notify();
        true
    }

    /// A right press on the editor: on a note space it picks what is under
    /// the pointer, as `canvas_right_press` says, and on a note page it
    /// picks an image under it, or keeps a selection it lands in, or puts
    /// the caret there. Then the menu for what it landed on opens.
    pub(super) fn right_press(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composition_holds_press(cx) {
            return;
        }
        if self.canvas.is_some() {
            self.canvas_right_press(event, window, cx);
            return;
        }
        self.layer_menu = None;
        cx.notify();
        if self.draw.is_some() {
            return;
        }
        window.focus(&self.focus, cx);
        let Some(frame) = self.frame.clone() else {
            return;
        };
        let at = self.view.to_page(event.position);
        if let Some(ix) = frame.image_at(at) {
            let block = frame.id(ix);
            self.move_head(Caret { block, offset: 0 }, false, Affinity::Downstream, cx);
            self.layer_menu = Some(EditorMenu {
                at: event.position,
                kind: MenuKind::Image(block),
            });
            return;
        }
        let Some((spot, affinity)) = frame.hit(at) else {
            return;
        };
        let caret = Caret {
            block: frame.id(spot.block),
            offset: spot.offset,
        };
        if !self.selection_holds(caret, cx) {
            self.move_head(caret, false, affinity, cx);
        }
        self.layer_menu = Some(EditorMenu {
            at: event.position,
            kind: MenuKind::Text,
        });
    }

    /// Whether `at` lies in the selection, ends included, so a right press
    /// there keeps it. A bare caret holds nothing.
    pub(super) fn selection_holds(&self, at: Caret, cx: &Context<Self>) -> bool {
        let Some(selection) = self.selection.filter(|s| !s.is_caret()) else {
            return false;
        };
        let doc = self.document(cx);
        let order = |caret: Caret| doc.index_of(caret.block).map(|ix| (ix, caret.offset));
        let (Some(a), Some(b), Some(at)) =
            (order(selection.anchor), order(selection.head), order(at))
        else {
            return false;
        };
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        start <= at && at <= end
    }

    /// The open right-click menu, while what it acts on is still there.
    pub(super) fn layer_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let EditorMenu { at, kind } = self.layer_menu?;
        let rows = match kind {
            MenuKind::Text => {
                let spans = self.selection.is_some_and(|s| !s.is_caret());
                let card = self.selection?.head.block;
                let mut rows = vec![
                    MenuRow::new("menu-cut", tx("Cut"), |e: &mut Self, w, cx| {
                        e.cut(&Cut, w, cx)
                    })
                    .bound(boxed::<Cut>, PAGE)
                    .enabled(spans),
                    MenuRow::new("menu-copy", tx("Copy"), |e: &mut Self, w, cx| {
                        e.copy(&Copy, w, cx)
                    })
                    .bound(boxed::<Copy>, PAGE)
                    .enabled(spans),
                    MenuRow::new("menu-paste", tx("Paste"), |e: &mut Self, w, cx| {
                        e.paste(&Paste, w, cx)
                    })
                    .bound(boxed::<Paste>, PAGE)
                    .enabled(crate::replay::read_clipboard(cx).is_some()),
                    MenuRow::new(
                        "menu-select-all",
                        tx("Select all"),
                        |e: &mut Self, w, cx| e.select_all(&SelectAll, w, cx),
                    )
                    .bound(boxed::<SelectAll>, PAGE)
                    .rule(),
                ];
                // On a note space the box being written in can be copied
                // whole, as a picked one can.
                if self.canvas.is_some() && !self.pdf {
                    rows.push(MenuRow::new(
                        "menu-duplicate",
                        tx("Duplicate box"),
                        |e: &mut Self, w, cx| e.duplicate_caret_box(w, cx),
                    ));
                }
                rows.extend(self.card_rows(card, theme, cx));
                rows.extend(self.table_rows(cx));
                rows
            }
            MenuKind::Image(block) => {
                if self.picked_image_block(cx) != Some(block) {
                    return None;
                }
                let mut rows = vec![
                    MenuRow::new(
                        "menu-copy-image",
                        tx("Copy image"),
                        |e: &mut Self, w, cx| e.copy(&Copy, w, cx),
                    )
                    .bound(boxed::<Copy>, PICKED_BOX),
                    MenuRow::new(
                        "menu-save-image",
                        tx("Save image as\u{2026}"),
                        move |e: &mut Self, w, cx| e.save_image_as(block, w, cx),
                    ),
                    MenuRow::new(
                        "menu-alt-text",
                        tx("Alt text\u{2026}"),
                        move |e: &mut Self, w, cx| e.open_alt(block, w, cx),
                    ),
                ];
                if self.canvas.is_some() {
                    rows.push(
                        MenuRow::new("menu-duplicate", tx("Duplicate"), |e: &mut Self, w, cx| {
                            e.duplicate_pick(w, cx);
                        })
                        .bound(boxed::<ToggleDraw>, PICKED_BOX),
                    );
                }
                if self.canvas.is_some() {
                    rows.extend(layer_rows());
                    rows.push(zoom_row());
                }
                rows.push(
                    MenuRow::new("menu-delete", tx("Delete"), |e: &mut Self, w, cx| {
                        e.delete_from_menu(w, cx)
                    })
                    .bound(boxed::<Delete>, PICKED_BOX)
                    .rule(),
                );
                if self.canvas.is_some() {
                    rows.push(lock_row());
                }
                rows
            }
            MenuKind::Items => {
                self.pick_now()?;
                let card = self.picked_card(cx);
                let mut rows = self.view_rows(cx);
                rows.extend(layer_rows());
                rows.extend([
                    MenuRow::new("menu-cut", tx("Cut"), |e: &mut Self, w, cx| {
                        e.cut(&Cut, w, cx)
                    })
                    .bound(boxed::<Cut>, PICKED_BOX)
                    .rule(),
                    MenuRow::new("menu-copy", tx("Copy"), |e: &mut Self, w, cx| {
                        e.copy(&Copy, w, cx)
                    })
                    .bound(boxed::<Copy>, PICKED_BOX),
                    MenuRow::new("menu-paste", tx("Paste"), |e: &mut Self, w, cx| {
                        e.paste(&Paste, w, cx)
                    })
                    .bound(boxed::<Paste>, PICKED_BOX)
                    .enabled(crate::replay::read_clipboard(cx).is_some()),
                    MenuRow::new("menu-duplicate", tx("Duplicate"), |e: &mut Self, w, cx| {
                        e.duplicate_pick(w, cx);
                    })
                    .bound(boxed::<ToggleDraw>, PICKED_BOX),
                ]);
                // A line's label, which a double click or Enter also opens.
                if let Some(line) = self.picked_line(cx) {
                    let id = line.id();
                    let name = match line.label().is_empty() {
                        true => trc("canvas line", "Add label"),
                        false => tx("Edit label"),
                    };
                    rows.push(
                        MenuRow::new("menu-line-label", name, move |e: &mut Self, w, cx| {
                            e.open_label(id, w, cx)
                        })
                        .keys("Enter"),
                    );
                }
                if self.document(cx).layout() == flumen_model::Layout::Canvas {
                    rows.push(MenuRow::new(
                        "menu-frame",
                        tx("Frame selection"),
                        |e: &mut Self, w, cx| e.frame_pick(w, cx),
                    ));
                }
                rows.push(
                    MenuRow::new("menu-delete", tx("Delete"), |e: &mut Self, w, cx| {
                        e.delete_from_menu(w, cx)
                    })
                    .bound(boxed::<Delete>, PICKED_BOX)
                    .rule(),
                );
                rows.push(lock_row());
                if let Some(card) = card {
                    rows.extend(self.card_rows(card, theme, cx));
                }
                rows
            }
            MenuKind::Joined(end) => self.joined_rows(end),
            MenuKind::Table { block, part } => self.table_part_rows(block, part, cx),
            MenuKind::Locked(item) => vec![MenuRow::new(
                "menu-unlock",
                tx("Unlock"),
                move |e: &mut Self, w, cx| e.unlock_item(item, w, cx),
            )],
            MenuKind::Paste => vec![
                MenuRow::new("menu-paste", tx("Paste"), |e: &mut Self, w, cx| {
                    e.paste(&Paste, w, cx)
                })
                .bound(boxed::<Paste>, PICKED_BOX)
                .enabled(crate::replay::read_clipboard(cx).is_some()),
                MenuRow::new(
                    "menu-link-card",
                    tx("Link card\u{2026}"),
                    move |e: &mut Self, w, cx| e.link_card_here(at, w, cx),
                )
                .rule(),
                MenuRow::new(
                    "menu-grid",
                    match super::draw_prefs::dots(cx) {
                        true => tx("Hide dot grid"),
                        false => tx("Show dot grid"),
                    },
                    |e: &mut Self, _, cx| e.toggle_grid(cx),
                )
                .bound(boxed::<ToggleGrid>, SPACE)
                .rule(),
                MenuRow::new("menu-fit", tx("Fit"), |e: &mut Self, _, cx| {
                    e.zoom_to_fit(cx)
                })
                .bound(boxed::<FitAll>, SPACE),
            ],
        };
        let (id, label) = match kind {
            MenuKind::Items | MenuKind::Locked(_) => ("layer-menu", tx("Layer")),
            MenuKind::Image(_) => ("image-menu", tx("Image")),
            MenuKind::Joined(_) => ("join-menu", tx("Make and join")),
            MenuKind::Table { .. } => ("table-menu", tx("Table")),
            MenuKind::Text | MenuKind::Paste => ("edit-menu", tx("Edit")),
        };
        // What a line let go on empty canvas makes is a few short words,
        // over the canvas where it lands.
        let menu = match kind {
            MenuKind::Joined(_) => crate::context_menu::small_menu,
            _ => menu,
        };
        Some(menu(
            id,
            label,
            at,
            rows,
            theme,
            |editor, _| editor.layer_menu = None,
            cx,
        ))
    }

    /// A card's own rows: its colour from the tag palette. None for a block
    /// that isn't a card.
    fn card_rows(&self, card: BlockId, theme: &Theme, cx: &Context<Self>) -> Vec<MenuRow<Self>> {
        let Some(block) = self
            .document(cx)
            .block(card)
            .filter(|b| b.kind() == BlockKind::Card)
        else {
            return vec![];
        };
        let now = block.color();
        let pick = move |color: Option<TagColor>| {
            move |e: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
                e.set_card_color(card, color, w, cx)
            }
        };
        let mut swatches = vec![Swatch::new(
            "card-color-none",
            tx("No colour"),
            None,
            now.is_none(),
            pick(None),
        )];
        swatches.extend(CARD_COLORS.into_iter().map(|(id, color)| {
            Swatch::new(
                id,
                color.label(),
                Some(theme.tag(color).1),
                now == Some(color),
                pick(Some(color)),
            )
        }));
        let suspended = self.library.read(cx).card_suspended(card);
        let study = match suspended {
            true => MenuRow::new(
                "menu-card-resume",
                tx("Resume studying"),
                move |e: &mut Self, _, cx| e.suspend_card(card, false, cx),
            ),
            false => MenuRow::new(
                "menu-card-suspend",
                tx("Suspend from studying"),
                move |e: &mut Self, _, cx| e.suspend_card(card, true, cx),
            ),
        };
        vec![
            MenuRow::swatches("menu-card-color", tx("Colour"), swatches).rule(),
            study,
        ]
    }

    /// Takes a card out of Study until it is turned back on, or turns it
    /// back on.
    fn suspend_card(&mut self, card: BlockId, on: bool, cx: &mut Context<Self>) {
        let space = self.space;
        self.library.update(cx, |library, cx| {
            if library.set_card_suspended(space, card, on) {
                cx.notify();
            }
        });
        cx.notify();
    }

    /// Gives a card its colour, which its edge and Study show. One undo
    /// step.
    fn set_card_color(
        &mut self,
        card: BlockId,
        color: Option<TagColor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.document(cx).block(card).and_then(Block::color) == color {
            return;
        }
        self.begin_input();
        let at = self.canvas_selected();
        self.commit(at, Edit::SetColor { block: card, color }, window, cx);
    }

    /// The menu's Delete: the pick, or a Pages image under the caret.
    fn delete_from_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.delete_picked(window, cx) {
            self.delete(Dir::Forward, Unit::Grapheme, window, cx);
        }
    }

    /// Asks where to save the image of `block` and writes its file there,
    /// in its own format. A replay never opens the picker.
    fn save_image_as(&mut self, block: BlockId, window: &mut Window, cx: &mut Context<Self>) {
        let image = match self.document(cx).block(block).map(|block| block.kind()) {
            Some(BlockKind::Image { image, .. }) => image,
            _ => return,
        };
        let Some(store) = cx.try_global::<Images>().map(|images| images.0.clone()) else {
            return;
        };
        let ext = store.sniff_ext(image.hash).unwrap_or("png");
        let name = format!("image.{ext}");
        if replay::probing(cx) {
            eprintln!("replay: Save image as opens its picker only by hand");
            return;
        }
        let source = store.path(image.hash);
        let folder = crate::platform::documents_dir();
        let picked = crate::platform::prompt_for_new_path(&folder, &name, window, cx);
        cx.spawn_in(window, async move |_, _| {
            if let Some(Ok(mut path)) = crate::platform::dialog_answer(picked.await) {
                if path.extension().is_none() {
                    path.set_extension(ext);
                }
                if let Err(error) = std::fs::copy(&source, &path) {
                    eprintln!("flumen: the image was not saved: {error}");
                }
            }
        })
        .detach();
    }
}

/// The card colours, with each swatch's probe, in the tag palette's order.
const CARD_COLORS: [(&str, TagColor); 8] = [
    ("card-color-red", TagColor::Red),
    ("card-color-orange", TagColor::Orange),
    ("card-color-yellow", TagColor::Yellow),
    ("card-color-green", TagColor::Green),
    ("card-color-teal", TagColor::Teal),
    ("card-color-blue", TagColor::Blue),
    ("card-color-purple", TagColor::Purple),
    ("card-color-pink", TagColor::Pink),
];

impl DocumentEditor {
    /// What a note space's pick opens with: **Write** in a lone text box,
    /// and **Zoom to it**.
    fn view_rows(&self, cx: &Context<Self>) -> Vec<MenuRow<Self>> {
        if self.canvas.is_none() || self.pdf {
            return vec![];
        }
        let mut rows = vec![];
        if self.writable_pick(cx).is_some() {
            rows.push(
                MenuRow::new("menu-write", tx("Write"), |e: &mut Self, w, cx| {
                    e.canvas_enter(w, cx)
                })
                .keys("Enter"),
            );
        }
        if self.card_pick(cx).is_some() {
            rows.push(
                MenuRow::new("menu-open-card", tx("Open"), |e: &mut Self, w, cx| {
                    e.canvas_enter(w, cx)
                })
                .keys("Enter"),
            );
        }
        if self.link_card_picked(cx) {
            rows.push(MenuRow::new(
                "menu-edit-link-card",
                tx("Edit link card\u{2026}"),
                |e: &mut Self, w, cx| e.edit_link_card(w, cx),
            ));
        }
        rows.push(zoom_row());
        rows
    }
}

/// Zooms to what is picked.
fn zoom_row() -> MenuRow<DocumentEditor> {
    MenuRow::new(
        "menu-zoom-to",
        tx("Zoom to it"),
        |e: &mut DocumentEditor, w, cx| e.zoom_to_pick(w, cx),
    )
    .bound(boxed::<ZoomToPick>, PICKED_BOX)
}

/// Bring to front and Send to back. Stepping one place at a time stays on
/// `Ctrl+]` and `Ctrl+[`.
/// Locks what is picked in place.
fn lock_row() -> MenuRow<DocumentEditor> {
    MenuRow::new("menu-lock", tx("Lock"), |e: &mut DocumentEditor, w, cx| {
        e.lock_pick(w, cx)
    })
    .bound(boxed::<LockPick>, PICKED_BOX)
    .rule()
}

fn layer_rows() -> Vec<MenuRow<DocumentEditor>> {
    vec![
        MenuRow::new(
            "layer-front",
            tx("Bring to front"),
            |e: &mut DocumentEditor, w, cx| e.reorder_pick(Reorder::ToFront, w, cx),
        )
        .bound(boxed::<BringToFront>, PICKED_BOX)
        .rule(),
        MenuRow::new(
            "layer-back",
            tx("Send to back"),
            |e: &mut DocumentEditor, w, cx| e.reorder_pick(Reorder::ToBack, w, cx),
        )
        .bound(boxed::<SendToBack>, PICKED_BOX),
    ]
}
