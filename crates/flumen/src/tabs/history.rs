//! A note's History: its earlier versions in a list beside the note, newest
//! first, and the one picked shown read-only in the note's place, with
//! **Restore this version** and **Back to now** above it.

use crate::i18n::tr;
use flumen_model::{Day, Space, SpaceId, Timestamp, VersionCard};
use flumen_store::{VersionId, VersionInfo};
use gpui::{
    AnyElement, ClickEvent, Context, FocusHandle, KeyDownEvent, Role, ScrollHandle, SharedString,
    Window, div, prelude::*, px,
};

use super::Workspace;
use crate::clock::Clock;
use crate::keys;
use crate::platform;
use crate::replay::probe;
use crate::tasks::dates;
use crate::theme::Theme;

/// The width of the list of versions beside the note.
const LIST_WIDTH: f32 = 200.;
const ROW_HEIGHT: f32 = 28.;

/// The History open on one note.
pub(super) struct History {
    pub(super) note: SpaceId,
    /// `None` while the list loads.
    versions: Option<Result<Vec<VersionInfo>, String>>,
    /// The version shown in the note's place. `None` shows the note now.
    picked: Option<VersionId>,
    /// The name, folder, and tags the picked version holds, which a restore
    /// puts back too. `None` for a version kept before versions held them.
    card: Option<VersionCard>,
    /// The version being read, so a read a later pick replaced is dropped.
    reading: Option<VersionId>,
    /// Why the last version picked could not be shown.
    failed: Option<String>,
    scroll: ScrollHandle,
    /// The keys of the list's first row, which has them as History opens.
    now_row: FocusHandle,
}

impl Workspace {
    /// Whether History is open on `note`.
    pub fn history_note(&self) -> Option<SpaceId> {
        self.history.as_ref().map(|history| history.note)
    }

    /// Opens History beside `note`, which shows in its tab, lists its
    /// versions, and gives the list the keys: the arrows go through the
    /// versions, `Enter` shows one, and `Esc` leaves History whatever menu
    /// opened it.
    pub fn open_history(&mut self, note: SpaceId, window: &mut Window, cx: &mut Context<Self>) {
        self.close_history(cx);
        let now_row = keys::first_keys(cx);
        let library = self.library.read(cx);
        if library.space(note).is_none_or(|space| !space.is_active()) {
            return;
        }
        self.history = Some(History {
            note,
            versions: None,
            picked: None,
            card: None,
            reading: None,
            failed: None,
            scroll: ScrollHandle::new(),
            now_row: now_row.clone(),
        });
        // What was typed in the last moments is a version too, so the list
        // ends where the note is now.
        self.store.keep_version(note);
        let listed = self.store.versions(note);
        cx.spawn(async move |workspace, cx| {
            let listed = listed.await;
            let _ = workspace.update(cx, |workspace, cx| {
                if let Some(history) = workspace.history.as_mut().filter(|h| h.note == note) {
                    history.versions = Some(listed);
                    cx.notify();
                }
            });
        })
        .detach();
        // After the note, which takes the keys as it shows.
        cx.defer_in(window, move |_, window, cx| window.focus(&now_row, cx));
        cx.notify();
    }

    /// Closes History, and the note shows itself again.
    pub fn close_history(&mut self, cx: &mut Context<Self>) {
        let Some(history) = self.history.take() else {
            return;
        };
        let note = history.note;
        let previewed = self.library.update(cx, |library, cx| {
            let previewed = library.previewing(note);
            library.end_preview(note);
            cx.notify();
            previewed
        });
        if previewed && let Some(editor) = self.editors.get(&note) {
            editor.update(cx, |editor, cx| editor.reset_for_history(cx));
        }
        cx.notify();
    }

    /// Shows `version` in the note's place, or the note now for `None`.
    fn pick_version(&mut self, version: Option<VersionId>, cx: &mut Context<Self>) {
        let Some(history) = self.history.as_mut() else {
            return;
        };
        let note = history.note;
        history.failed = None;
        history.reading = version;
        let Some(version) = version else {
            history.picked = None;
            history.card = None;
            self.show_preview(note, None, cx);
            return;
        };
        let Some(layout) = self.library.read(cx).space(note).map(Space::layout) else {
            return;
        };
        let read = self.store.read_version_card(note, version, layout);
        cx.spawn(async move |workspace, cx| {
            let read = read.await;
            let _ = workspace.update(cx, |workspace, cx| {
                let Some(history) = workspace.history.as_mut() else {
                    return;
                };
                if history.note != note || history.reading != Some(version) {
                    return;
                }
                match read {
                    Ok((document, card)) => {
                        history.picked = Some(version);
                        history.card = card;
                        workspace.show_preview(note, Some(document), cx);
                    }
                    Err(reason) => {
                        history.failed = Some(reason);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn show_preview(
        &mut self,
        note: SpaceId,
        document: Option<flumen_model::Document>,
        cx: &mut Context<Self>,
    ) {
        let shown = self.library.update(cx, |library, cx| {
            let shown = match document {
                Some(document) => library.preview_version(note, document),
                None => {
                    library.end_preview(note);
                    true
                }
            };
            cx.notify();
            shown
        });
        if !shown && let Some(history) = self.history.as_mut() {
            history.picked = None;
            history.failed = Some(tr("This version can’t be shown.").into());
        }
        if let Some(editor) = self.editors.get(&note) {
            editor.update(cx, |editor, cx| editor.reset_for_history(cx));
        }
        cx.notify();
    }

    /// Brings the note back to the version shown, as one undo step, and
    /// closes History.
    fn restore_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(history) = self.history.as_ref() else {
            return;
        };
        let note = history.note;
        if history.picked.is_none() {
            return;
        }
        let card = history.card.clone();
        let library = self.library.read(cx);
        let Some(version) = library
            .previewing(note)
            .then(|| library.shown(note).cloned())
            .flatten()
        else {
            return;
        };
        let now = Clock::now(cx);
        // What shares a note with AI apps, which a restore never puts back
        // on a note they can't see now.
        let ai_tag = crate::mcp::get(cx)
            .map(|bridge| bridge.read(cx).settings().allowlist_tag.clone())
            .unwrap_or_else(|| self.library.read(cx).ai_tag().as_str().to_owned());
        self.library.update(cx, |library, cx| {
            if library.restore_version(note, &version, now)
                && let Some(card) = &card
            {
                library.restore_card(note, card, &ai_tag, now);
            }
            cx.notify();
        });
        // The restore ended the preview, so the editor starts over on the
        // note, which holds the version now.
        self.history = None;
        if let Some(editor) = self.editors.get(&note) {
            editor.update(cx, |editor, cx| editor.reset_for_history(cx));
        }
        self.focus_keyed_soon(window, cx);
        cx.notify();
    }

    /// Closes History when its note no longer shows in a pane.
    pub(super) fn follow_history(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.history_note() else {
            return;
        };
        let shown = self
            .panes()
            .into_iter()
            .any(|(_, shows)| shows.note() == Some(note));
        let active = self
            .library
            .read(cx)
            .space(note)
            .is_some_and(Space::is_active);
        if !shown || !active {
            self.close_history(cx);
        }
    }

    /// The pane's note with History around it: the bar above, and the list
    /// of versions beside it.
    pub(super) fn history_frame(
        &mut self,
        element: AnyElement,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(history) = self.history.as_ref() else {
            return element;
        };
        let now = Clock::now(cx);
        let picked = history.picked;
        let at = picked.and_then(|id| {
            history
                .versions
                .as_ref()
                .and_then(|listed| listed.as_ref().ok())
                .and_then(|versions| versions.iter().find(|v| v.id == id))
                .map(|v| v.at)
        });
        let caption: SharedString = match (&history.failed, at) {
            (Some(reason), _) => reason.clone().into(),
            (None, Some(at)) => {
                trf!("{version}, read-only", version = version_label(at, now)).into()
            }
            (None, None) => tr("Pick a version to see it here").into(),
        };
        let restore = keys::first_stop(keys::keep_keys_on_click(keys::tab_stop(
            div().id("history-restore"),
            Role::Button,
            tr("Restore this version"),
            theme,
        )))
        .flex_none()
        .px(px(10.))
        .py(px(4.))
        .rounded(px(6.))
        .text_size(px(12.))
        .map(|button| match picked.is_some() {
            true => {
                let hover = theme.accent_soft;
                button
                    .bg(theme.accent)
                    .text_color(theme.on_accent)
                    .hover(move |s| s.opacity(0.9).bg(hover))
                    .on_click(cx.listener(|workspace, _: &ClickEvent, window, cx| {
                        workspace.restore_picked(window, cx)
                    }))
            }
            false => button
                .border_1()
                .border_color(theme.border)
                .text_color(theme.faint),
        })
        .child(tr("Restore this version"))
        .child(probe("history-restore", 0));
        let hover = theme.hover;
        let back = keys::first_stop(keys::keep_keys_on_click(keys::tab_stop(
            div().id("history-back"),
            Role::Button,
            tr("Back to now"),
            theme,
        )))
        .flex_none()
        .px(px(10.))
        .py(px(4.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .text_size(px(12.))
        .hover(move |s| s.bg(hover))
        .on_click(cx.listener(|workspace, _: &ClickEvent, window, cx| {
            workspace.close_history(cx);
            workspace.focus_keyed_soon(window, cx);
        }))
        .child(tr("Back to now"))
        .child(probe("history-back", 0));
        let bar = div()
            .id("history-bar")
            .role(Role::Toolbar)
            .aria_label(tr("History"))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(40.))
            .px(px(12.))
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.chrome)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(match history.failed {
                        Some(_) => theme.warning_text,
                        None => theme.muted,
                    })
                    .child(caption),
            )
            .child(restore)
            .child(back);
        let list = self.history_list(now, theme, cx);
        div()
            .id("history")
            // Esc does what **Back to now** does, once nothing inside the
            // note took it: the note's own menus, find, and draw mode close
            // on it first, and so does a tab's open menu.
            .on_key_down(cx.listener(|workspace, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key != "escape" || event.keystroke.modifiers.modified() {
                    return;
                }
                cx.stop_propagation();
                if workspace.menu.take().is_none() {
                    workspace.close_history(cx);
                    workspace.focus_keyed_soon(window, cx);
                }
                cx.notify();
            }))
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .min_h_0()
            .child(bar)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(div().flex().flex_1().min_w_0().min_h_0().child(element))
                    .child(list),
            )
            .into_any_element()
    }

    fn history_list(&self, now: Timestamp, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let history = self.history.as_ref().expect("History is open");
        let picked = history.picked;
        // A version an AI app's change kept shows the AI mark, and its
        // tooltip names the app, the model, and the time.
        let row =
            |id: SharedString,
             label: String,
             ai: Option<String>,
             on: bool,
             pick: Option<VersionId>,
             nth: usize,
             cx: &mut Context<Self>| {
                let hover = theme.hover;
                let name = match &ai {
                    Some(tip) => trf!("{label}, by {tip}", label = label, tip = tip),
                    None => label.clone(),
                };
                // Before the note between them, where `Tab` writes, so the
                // list and the bar's two buttons follow each other.
                keys::first_stop(keys::keep_keys_on_click(keys::tab_stop(
                    div().id(id),
                    Role::ListBoxOption,
                    name,
                    theme,
                )))
                .when(nth == 0, |row| row.track_focus(&history.now_row))
                .aria_selected(on)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .h(px(ROW_HEIGHT))
                .px(px(12.))
                .text_size(px(12.))
                .map(|row| match on {
                    true => row.bg(theme.selected),
                    false => row.hover(move |s| s.bg(hover)),
                })
                .on_click(cx.listener(move |workspace, _: &ClickEvent, _, cx| {
                    workspace.pick_version(pick, cx)
                }))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .when_some(ai, |row, tip| {
                    let tip = SharedString::from(tip);
                    row.child(
                        div()
                            .flex_none()
                            .text_color(theme.ink_3)
                            .child(crate::ui::glyph(
                                crate::editor::icons::menu::AI,
                                crate::ui::ICON_SM,
                            )),
                    )
                    .tooltip(move |_, cx| {
                        let tip = tip.clone();
                        cx.new(|_| crate::settings::SettingTip(tip)).into()
                    })
                })
                .child(probe("history-row", nth))
                .into_any_element()
            };
        let mut rows = vec![row(
            "history-now".into(),
            tr("Now").into(),
            None,
            picked.is_none(),
            None,
            0,
            cx,
        )];
        match &history.versions {
            None => rows.push(note_line(tr("Loading\u{2026}"), theme)),
            Some(Err(reason)) => rows.push(note_line(reason, theme)),
            Some(Ok(versions)) if versions.is_empty() => rows.push(note_line(
                tr("No earlier versions yet. Flumen keeps one when you stop editing for a few minutes."),
                theme,
            )),
            Some(Ok(versions)) => {
                let labels = distinct_labels(versions, now);
                for (ix, (version, label)) in versions.iter().zip(labels).enumerate() {
                    let ai = version.ai_app.as_deref().map(|app| {
                        let local = platform::local_time(version.at);
                        ai_version_tip(app, version.ai_model.as_deref(), local.hour, local.minute)
                    });
                    rows.push(row(
                        format!("history-version-{ix}").into(),
                        label,
                        ai,
                        picked == Some(version.id),
                        Some(version.id),
                        ix + 1,
                        cx,
                    ));
                }
                // What a version can't put back, and where it is undone.
                rows.push(note_line(
                    tr("Renaming a tag, or moving a note to the Trash, isn\u{2019}t a version: undo it from its notice, or restore the note from the Trash."),
                    theme,
                ));
            }
        }
        div()
            .id("history-list")
            .role(Role::ListBox)
            .aria_label(tr("Versions"))
            .key_context(keys::ITEMS)
            .flex()
            .flex_col()
            .flex_none()
            .w(px(LIST_WIDTH))
            .h_full()
            .border_l_1()
            .border_color(theme.border)
            .bg(theme.chrome)
            .overflow_y_scroll()
            .track_scroll(&history.scroll)
            .py(px(4.))
            .children(rows)
            .child(probe("history-list", 0))
            .into_any_element()
    }
}

fn note_line(text: &str, theme: &Theme) -> AnyElement {
    crate::ui::says(div().id("history-note"), text.to_string())
        .px(px(12.))
        .py(px(6.))
        .text_size(px(12.))
        .text_color(theme.muted)
        .child(SharedString::from(text.to_string()))
        .into_any_element()
}

/// When a version was kept, as its row says it: "Today 14:05", "Yesterday
/// 9:30", "Mon 3 Nov 14:05" within the week, then "Mon 3 Nov", which keeps
/// one a day, and the year once it isn't this one.
pub fn version_label(at: Timestamp, now: Timestamp) -> String {
    let local = platform::local_time(at);
    let today = platform::local_day(now);
    label_of(local.day, local.hour, local.minute, today, false)
}

/// `version_label` where it fills a place inside a sentence, as in a row
/// of Recent AI changes: "today" and "yesterday" take their sentence
/// entries, which many languages write in lower case. English reads as
/// `version_label`.
pub fn version_label_in_sentence(at: Timestamp, now: Timestamp) -> String {
    let local = platform::local_time(at);
    let today = platform::local_day(now);
    label_of(local.day, local.hour, local.minute, today, true)
}

/// Each version's label, with its seconds where two side by side would
/// read the same, as a restore and the version before it do.
fn distinct_labels(versions: &[VersionInfo], now: Timestamp) -> Vec<String> {
    let labels: Vec<String> = versions.iter().map(|v| version_label(v.at, now)).collect();
    labels
        .iter()
        .enumerate()
        .map(|(ix, label)| {
            let twin = (ix > 0 && labels[ix - 1] == *label)
                || labels.get(ix + 1).is_some_and(|next| next == label);
            match twin && label.contains(':') {
                // A zone's offset is whole minutes, so the seconds are the
                // same in every zone.
                true => format!(
                    "{label}:{:02}",
                    versions[ix].at.as_millis().div_euclid(1000).rem_euclid(60)
                ),
                false => label.clone(),
            }
        })
        .collect()
}

/// What an AI version's tooltip says: the app, the model when the agent
/// gave one, and the time, as "Codex · GPT-6 Luna · 10:42".
pub fn ai_version_tip(app: &str, model: Option<&str>, hour: u16, minute: u16) -> String {
    let time = format!("{hour:02}:{minute:02}");
    match model.map(str::trim).filter(|model| !model.is_empty()) {
        Some(model) => format!("{app} \u{b7} {model} \u{b7} {time}"),
        None => format!("{app} \u{b7} {time}"),
    }
}

fn label_of(day: Day, hour: u16, minute: u16, today: Day, in_sentence: bool) -> String {
    let time = format!("{hour:02}:{minute:02}");
    let (year, ..) = day.civil();
    match (today.days() - day.days(), in_sentence) {
        (0, false) => trf!("Today {time}", time = time),
        (1, false) => trf!("Yesterday {time}", time = time),
        (0, true) => trcf!("inside a sentence", "Today {time}", time = time),
        (1, true) => trcf!("inside a sentence", "Yesterday {time}", time = time),
        (2..=6, _) => trcf!(
            "date: day and time",
            "{day} {time}",
            day = dates::short(day),
            time = time
        ),
        _ if year == today.civil().0 => dates::short(day),
        _ => trcf!(
            "date: short date and year",
            "{date} {year}",
            date = dates::short(day),
            year = year
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ai_version_tip_names_the_app_the_model_and_the_time() {
        assert_eq!(
            ai_version_tip("Codex", Some("GPT-6 Luna"), 10, 42),
            "Codex \u{b7} GPT-6 Luna \u{b7} 10:42"
        );
        assert_eq!(
            ai_version_tip("Claude Code", None, 9, 5),
            "Claude Code \u{b7} 09:05"
        );
        assert_eq!(
            ai_version_tip("Claude Code", Some("  "), 9, 5),
            "Claude Code \u{b7} 09:05",
            "a blank model is no model"
        );
    }

    #[test]
    fn a_label_says_the_day_and_the_time_while_it_keeps_more_than_one_a_day() {
        let today = Day::from_days(20_395);
        let label = |back: i32| label_of(Day::from_days(today.days() - back), 14, 5, today, false);
        assert_eq!(label(0), "Today 14:05");
        assert_eq!(label(1), "Yesterday 14:05");
        assert!(label(3).ends_with(" 14:05"), "{}", label(3));
        assert!(!label(10).contains(':'), "{}", label(10));
        assert!(label(400).ends_with(&format!("{}", Day::from_days(today.days() - 400).civil().0)));
    }
}
