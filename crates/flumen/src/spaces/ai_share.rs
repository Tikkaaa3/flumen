//! Sharing with AI apps in the notes bar (M31): **Share with AI** on a
//! folder's menu, the one small AI mark on shared folders and on the notes
//! AI apps can see, and the question a move asks before it makes a private
//! note visible to them.
//!
//! The marks and the question use the visibility rule with the allowlist
//! tag from Local AI settings, no project, and not strict: what any
//! connected AI app could see at most.

use flumen_model::{AiScope, DEFAULT_AI_TAG, FolderId, Library, Persist, SpaceId};
use gpui::{AnyElement, App, Context, Role, SharedString, Window, div, prelude::*, px};

use super::SpacesPage;
use super::bar_tree::TreeUndo;
use super::tags::{Control, popover_button};
use crate::platform::{CAPTION_FONT, GLYPH_AI};
use crate::replay::probe;
use crate::theme::Theme;

/// What every AI app could see at most: the allowlist tag from Local AI
/// settings, no project, not strict.
pub(super) fn bar_scope(cx: &App) -> AiScope {
    let tag = crate::mcp::get(cx).map_or_else(
        || DEFAULT_AI_TAG.to_owned(),
        |mcp| mcp.read(cx).settings().allowlist_tag.clone(),
    );
    AiScope::new(tag)
}

/// Why a folder or a note shows the AI mark.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Shared {
    /// The folder itself is shared.
    Own,
    /// It sits in this shared folder, by name.
    Through(String),
    /// The note carries the allowlist tag, by name.
    Tag(String),
}

impl Shared {
    /// The mark's tooltip.
    pub(super) fn tip(&self) -> String {
        match self {
            Shared::Own => "Shared with AI apps".to_owned(),
            Shared::Through(folder) => {
                format!("Shared with AI apps, through \u{201c}{folder}\u{201d}")
            }
            Shared::Tag(tag) => format!("Shared with AI apps by its #{tag} tag"),
        }
    }
}

/// The nearest folder from `id` up that is shared itself.
fn shared_root<P: Persist>(library: &Library<P>, id: FolderId) -> Option<FolderId> {
    let mut at = Some(id);
    let mut steps = 0;
    while let Some(folder) = at.and_then(|id| library.folder(id)) {
        if folder.shared_with_ai() {
            return Some(folder.id());
        }
        steps += 1;
        if steps > 256 {
            return None;
        }
        at = folder.parent();
    }
    None
}

/// Why folder `id` shows the AI mark, if it does.
pub(super) fn folder_mark<P: Persist>(library: &Library<P>, id: FolderId) -> Option<Shared> {
    let root = shared_root(library, id)?;
    if root == id {
        return Some(Shared::Own);
    }
    library
        .folder(root)
        .map(|folder| Shared::Through(folder.name().to_owned()))
}

/// Why note `space` shows the AI mark, if it does: AI apps see it.
pub(super) fn note_mark<P: Persist>(
    library: &Library<P>,
    space: SpaceId,
    scope: &AiScope,
) -> Option<Shared> {
    if !library.ai_visible(space, scope) {
        return None;
    }
    let through = library
        .space_folder(space)
        .and_then(|folder| shared_root(library, folder))
        .and_then(|root| library.folder(root))
        .map(|folder| Shared::Through(folder.name().to_owned()));
    Some(through.unwrap_or_else(|| Shared::Tag(scope.allowlist_tag.clone())))
}

/// Whether AI apps see `space` now, in the Trash or not.
fn seen<P: Persist>(library: &Library<P>, space: SpaceId, scope: &AiScope) -> bool {
    library.ai_visible(space, scope) || library.ai_visible_trashed(space, scope).is_some()
}

/// Whether `target` is a folder that is shared.
fn shared_target<P: Persist>(library: &Library<P>, target: Option<FolderId>) -> bool {
    target.is_some_and(|folder| library.folder_shared(folder))
}

/// Whether moving note `space` to `target` lets AI apps see it when they
/// don't now: it goes into a shared folder.
pub(super) fn note_move_shares<P: Persist>(
    library: &Library<P>,
    space: SpaceId,
    target: Option<FolderId>,
    scope: &AiScope,
) -> bool {
    library.space_folder(space) != target
        && shared_target(library, target)
        && library.space(space).is_some_and(|note| !note.is_inbox())
        && !seen(library, space, scope)
}

/// The notes in folder `folder` or below, in the Trash or not, that moving
/// it into `target` lets AI apps see when they don't now: every one of
/// them, when `target` is shared.
pub(super) fn folder_move_shares<P: Persist>(
    library: &Library<P>,
    folder: FolderId,
    target: Option<FolderId>,
    scope: &AiScope,
) -> Vec<SpaceId> {
    if !shared_target(library, target) {
        return vec![];
    }
    library
        .active()
        .chain(library.trashed())
        .filter(|note| !note.is_inbox())
        .map(|note| note.id())
        .filter(|id| {
            library
                .space_folder(*id)
                .is_some_and(|at| library.folder_within(at, folder))
        })
        .filter(|id| !seen(library, *id, scope))
        .collect()
}

/// The question a move asks before AI apps see what it moves: its title
/// line and the line under it.
pub(super) fn question(name: &str, folder: &str, note: bool) -> (String, String) {
    let what = if note { "this note" } else { "the notes in it" };
    (
        format!("Share \u{201c}{name}\u{201d} with AI apps?"),
        format!("\u{201c}{folder}\u{201d} is shared, so connected AI apps will see {what}."),
    )
}

/// What a move that asks first does once **Move and share** is pressed.
pub(super) enum ShareMove {
    Note {
        space: SpaceId,
        target: Option<FolderId>,
    },
    Folder {
        folder: FolderId,
        target: Option<FolderId>,
    },
    /// The notice line's Undo, which puts a note or folder back in a
    /// shared folder it was moved out of while a note it holds is private.
    Undo(TreeUndo),
}

/// A move waiting on the question.
pub(super) struct ShareAsk {
    pub(super) title: String,
    pub(super) detail: String,
    pub(super) act: ShareMove,
}

impl SpacesPage {
    /// Asks before `act`, with **Cancel** taking the keys, so a stray
    /// Enter keeps the note private.
    pub(super) fn ask_share(
        &mut self,
        (title, detail): (String, String),
        act: ShareMove,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.popover = None;
        self.notice = None;
        self.share_ask = Some(ShareAsk { title, detail, act });
        self.controls.focus(Control::ShareCancel, window, cx);
        cx.notify();
    }

    /// Closes the question; `share` does the move it asked about.
    pub(super) fn answer_share(
        &mut self,
        share: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ask) = self.share_ask.take() else {
            return;
        };
        if share {
            match ask.act {
                ShareMove::Note { space, target } => self.move_note_now(space, target, cx),
                ShareMove::Folder { folder, target } => self.move_folder_now(folder, target, cx),
                ShareMove::Undo(undo) => self.undo_tree_now(undo, cx),
            }
        }
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    /// The question, at the top of the tree, while a move waits on it.
    pub(super) fn share_ask_card(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let ask = self.share_ask.as_ref()?;
        let cancel = self.controls.handle(Control::ShareCancel, cx);
        let confirm = self.controls.handle(Control::ShareConfirm, cx);
        let accent = theme.accent;
        Some(
            div()
                .flex_none()
                .px(px(6.))
                .pt(px(4.))
                .child(
                    div()
                        .id("share-ask")
                        .role(Role::AlertDialog)
                        .aria_label(SharedString::from(format!("{} {}", ask.title, ask.detail)))
                        .relative()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .p(px(10.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.raised)
                        .child(probe("share-ask", 0))
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex_none()
                                        .pt(px(2.))
                                        .font_family(CAPTION_FONT)
                                        .text_size(px(11.))
                                        .text_color(theme.muted)
                                        .child(GLYPH_AI),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(12.5))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(theme.text)
                                        .child(ask.title.clone()),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(theme.muted)
                                .child(ask.detail.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(6.))
                                .child(
                                    popover_button("share-cancel", "Cancel", &cancel, theme)
                                        .text_size(px(12.))
                                        .child(probe("share-cancel", 0))
                                        .on_click(cx.listener(|page, _, window, cx| {
                                            page.answer_share(false, window, cx)
                                        })),
                                )
                                .child(
                                    popover_button(
                                        "share-confirm",
                                        "Move and share",
                                        &confirm,
                                        theme,
                                    )
                                    .text_size(px(12.))
                                    .text_color(accent)
                                    .border_color(accent)
                                    .child(probe("share-confirm", 0))
                                    .on_click(cx.listener(
                                        |page, _, window, cx| page.answer_share(true, window, cx),
                                    )),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Shares folder `id` with AI apps, or stops sharing it, from its menu.
    pub(super) fn set_shared(&mut self, id: FolderId, shared: bool, cx: &mut Context<Self>) {
        let Some(name) = self
            .library
            .read(cx)
            .folder(id)
            .map(|folder| folder.name().to_owned())
        else {
            return;
        };
        let mut done = Err(flumen_model::Refused);
        self.edit(cx, |library, now| {
            done = library
                .set_folder_shared(id, shared, now)
                .map(|()| library.last_ai_tagging());
        });
        let Ok(tagging) = done else {
            return;
        };
        if shared {
            let text = format!("Shared \u{201c}{name}\u{201d} with AI apps.");
            let undo = TreeUndo::Share {
                folder: id,
                tagging,
            };
            self.offer_undo(text, undo, cx);
            return;
        }
        let library = self.library.read(cx);
        let text = match folder_mark(library, id) {
            Some(Shared::Through(through)) => format!(
                "\u{201c}{name}\u{201d} is still shared with AI apps, through \u{201c}{through}\u{201d}."
            ),
            _ => format!("Stopped sharing \u{201c}{name}\u{201d} with AI apps."),
        };
        self.notice = Some(super::Notice::Brief(text));
        cx.notify();
    }
}

/// The AI mark beside a row's name, with its tooltip.
pub(super) fn mark(id: SharedString, shared: &Shared, theme: &Theme) -> AnyElement {
    let tip: SharedString = shared.tip().into();
    div()
        .id(id)
        .flex_none()
        .font_family(CAPTION_FONT)
        .text_size(px(10.))
        .text_color(theme.faint)
        .tooltip(move |_, cx| {
            let tip = tip.clone();
            cx.new(|_| crate::settings::SettingTip(tip)).into()
        })
        .child(GLYPH_AI)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use flumen_model::{Change, Layout, Page, Snapshot, TagName, Timestamp, UiState};

    use super::*;

    type Lib = Library<Vec<Vec<Change>>>;

    fn t(millis: i64) -> Timestamp {
        Timestamp::from_millis(millis)
    }

    fn open() -> Lib {
        Library::open(
            Snapshot {
                ui: UiState::new(Page::Spaces, None),
                ..Snapshot::default()
            },
            vec![],
            t(0),
        )
    }

    fn note(lib: &mut Lib, folder: Option<FolderId>) -> SpaceId {
        let id = lib.new_note(Layout::Pages, t(5)).unwrap();
        lib.set_space_folder(id, folder).unwrap();
        id
    }

    fn folder(lib: &mut Lib, name: &str, parent: Option<FolderId>, shared: bool) -> FolderId {
        let id = lib.create_folder(name, parent, t(1)).unwrap();
        lib.set_folder_shared(id, shared, t(2)).unwrap();
        id
    }

    fn tag_ai(lib: &mut Lib, space: SpaceId) {
        lib.tag_space(space, &TagName::parse("ai").unwrap(), t(6))
            .unwrap();
    }

    fn scope() -> AiScope {
        AiScope::new("ai")
    }

    #[test]
    fn a_private_note_asks_before_it_goes_into_a_shared_folder() {
        let mut lib = open();
        let shared = folder(&mut lib, "Projects", None, true);
        let inside = folder(&mut lib, "Plans", Some(shared), false);
        let private = folder(&mut lib, "Diary", None, false);
        let n = note(&mut lib, Some(private));
        let s = scope();
        assert!(note_move_shares(&lib, n, Some(shared), &s));
        assert!(
            note_move_shares(&lib, n, Some(inside), &s),
            "a folder inside a shared one is shared too"
        );
        assert!(
            !note_move_shares(&lib, n, None, &s),
            "the top level is never shared"
        );
        let other = folder(&mut lib, "Other", None, false);
        assert!(!note_move_shares(&lib, n, Some(other), &s));
    }

    #[test]
    fn a_note_ai_apps_see_already_moves_without_asking() {
        let mut lib = open();
        let shared = folder(&mut lib, "Projects", None, true);
        let tagged = note(&mut lib, None);
        tag_ai(&mut lib, tagged);
        assert!(!note_move_shares(&lib, tagged, Some(shared), &scope()));
        let other = folder(&mut lib, "Topics", None, true);
        let inside = note(&mut lib, Some(other));
        assert!(!note_move_shares(&lib, inside, Some(shared), &scope()));
        assert!(
            !note_move_shares(&lib, inside, Some(other), &scope()),
            "a move to where it is is no move"
        );
    }

    #[test]
    fn a_folder_of_private_notes_asks_before_it_goes_into_a_shared_one() {
        let mut lib = open();
        let shared = folder(&mut lib, "Projects", None, true);
        let moved = folder(&mut lib, "Plans", None, false);
        let deeper = folder(&mut lib, "Old", Some(moved), false);
        let a = note(&mut lib, Some(moved));
        let b = note(&mut lib, Some(deeper));
        let tagged = note(&mut lib, Some(moved));
        tag_ai(&mut lib, tagged);
        let trashed = note(&mut lib, Some(deeper));
        lib.trash_space(trashed, t(7));
        let mut shares = folder_move_shares(&lib, moved, Some(shared), &scope());
        shares.sort();
        let mut want = vec![a, b, trashed];
        want.sort();
        assert_eq!(shares, want, "every private note below it, the Trash too");
        assert!(folder_move_shares(&lib, moved, None, &scope()).is_empty());
        let private = folder(&mut lib, "Diary", None, false);
        assert!(folder_move_shares(&lib, moved, Some(private), &scope()).is_empty());
    }

    #[test]
    fn an_empty_or_shared_folder_moves_without_asking() {
        let mut lib = open();
        let shared = folder(&mut lib, "Projects", None, true);
        let empty = folder(&mut lib, "Empty", None, false);
        assert!(folder_move_shares(&lib, empty, Some(shared), &scope()).is_empty());
        let own = folder(&mut lib, "Topics", None, true);
        note(&mut lib, Some(own));
        assert!(folder_move_shares(&lib, own, Some(shared), &scope()).is_empty());
    }

    #[test]
    fn the_mark_shows_on_shared_folders_and_the_notes_ai_apps_see() {
        let mut lib = open();
        let shared = folder(&mut lib, "Projects", None, true);
        let inside = folder(&mut lib, "Plans", Some(shared), false);
        let private = folder(&mut lib, "Diary", None, false);
        assert_eq!(folder_mark(&lib, shared), Some(Shared::Own));
        assert_eq!(
            folder_mark(&lib, inside),
            Some(Shared::Through("Projects".into()))
        );
        assert_eq!(folder_mark(&lib, private), None);
        let s = scope();
        let in_plans = note(&mut lib, Some(inside));
        assert_eq!(
            note_mark(&lib, in_plans, &s),
            Some(Shared::Through("Projects".into()))
        );
        let diary = note(&mut lib, Some(private));
        assert_eq!(note_mark(&lib, diary, &s), None);
        tag_ai(&mut lib, diary);
        assert_eq!(note_mark(&lib, diary, &s), Some(Shared::Tag("ai".into())));
        let trashed = note(&mut lib, Some(shared));
        lib.trash_space(trashed, t(8));
        assert_eq!(
            note_mark(&lib, trashed, &s),
            None,
            "the tree lists no trashed note"
        );
    }

    #[test]
    fn the_mark_follows_the_allowlist_tag_from_settings() {
        let mut lib = open();
        let n = note(&mut lib, None);
        lib.tag_space(n, &TagName::parse("llm").unwrap(), t(6))
            .unwrap();
        assert_eq!(note_mark(&lib, n, &scope()), None);
        assert_eq!(
            note_mark(&lib, n, &AiScope::new("llm")),
            Some(Shared::Tag("llm".into()))
        );
    }

    #[test]
    fn stopping_sharing_takes_the_marks_away() {
        let mut lib = open();
        let shared = folder(&mut lib, "Projects", None, true);
        let n = note(&mut lib, Some(shared));
        lib.set_folder_shared(shared, false, t(9)).unwrap();
        assert_eq!(folder_mark(&lib, shared), None);
        assert_eq!(note_mark(&lib, n, &scope()), None);
    }

    #[test]
    fn putting_a_note_back_asks_when_ai_apps_dont_see_it_now() {
        // An Undo into a shared folder asks as a drag does, even for a note
        // AI apps saw before the move: moving it out took its #ai tag off.
        let mut lib = open();
        let shared = folder(&mut lib, "Projects", None, true);
        let private = folder(&mut lib, "Diary", None, false);
        let n = note(&mut lib, Some(shared));
        let s = scope();
        assert!(
            note_mark(&lib, n, &s).is_some(),
            "the shared folder tagged it"
        );
        lib.set_space_folder(n, Some(private)).unwrap();
        assert!(note_mark(&lib, n, &s).is_none(), "the move out untagged it");
        assert!(note_move_shares(&lib, n, Some(shared), &s));

        let moved = folder(&mut lib, "Plans", Some(shared), false);
        let a = note(&mut lib, Some(moved));
        lib.move_folder(moved, None, t(10)).unwrap();
        assert_eq!(
            folder_move_shares(&lib, moved, Some(shared), &s),
            vec![a],
            "a folder put back asks for the notes AI apps don't see now"
        );
    }

    #[test]
    fn the_tooltip_and_the_question_read_plainly() {
        assert_eq!(Shared::Own.tip(), "Shared with AI apps");
        assert_eq!(
            Shared::Through("Projects".into()).tip(),
            "Shared with AI apps, through \u{201c}Projects\u{201d}"
        );
        assert_eq!(
            Shared::Tag("ai".into()).tip(),
            "Shared with AI apps by its #ai tag"
        );
        let (title, detail) = question("Sync plan", "Flumen", true);
        assert_eq!(title, "Share \u{201c}Sync plan\u{201d} with AI apps?");
        assert_eq!(
            detail,
            "\u{201c}Flumen\u{201d} is shared, so connected AI apps will see this note."
        );
        let (_, detail) = question("Plans", "Flumen", false);
        assert!(detail.ends_with("will see the notes in it."));
    }
}
