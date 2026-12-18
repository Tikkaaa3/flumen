//! The **Local AI (MCP)** section of Settings.
//!
//! Off by default. Lets the user opt in, pick read-only vs read+edit/create
//! access for allowlist-tagged notes (never permanent delete), let AI apps
//! move those notes to the Trash (off by default), customize the
//! allowlist tag (default `#ai`), toggle Tasks and Focus timer tools, and
//! connect detected AI apps (Claude Code, the Claude app, Codex,
//! Antigravity, Gemini CLI, OpenCode, Pi, Cursor, Windsurf, VS Code
//! Copilot) with one click, each by the `flumen` command or by MCP, with
//! its project folder and Strict.

use crate::i18n::{tr, trc, tx};
use flumen_model::{AiScope, parse_allowlist_tag};
use gpui::{
    Anchor, AnyElement, App, ClickEvent, Context, Entity, Focusable, Pixels, Point, Role,
    SharedString, Subscription, Toggled, Window, div, prelude::*, px,
};

use super::clients::{ClientKind, ClientStatus, DetectedClient, detect_clients, wanted_way};
use super::settings::{ConnectionSettings, WayIn};
use super::{AskLevel, McpBridge, NotesAccess, mcp_command};
use crate::keys;
use crate::picker::{Dismissed, PickKey, PickRow, Picked, Picker, popup_frame};
use crate::replay::probe;
use crate::settings::{
    button_frame, detail_text, detail_tip, dropdown, group_box, group_heading, group_rule, nested,
    setting_row,
};
use crate::text_field::{Submitted, TextField};
use crate::theme::Theme;

/// The project row's choice that takes the project from the folder an app
/// works in.
const FROM_REPO: &str = tx("From the repo folder name");

/// A choice the page shows as a dropdown, whose menu is open.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Choice {
    Notes,
    Ask,
    Way(ClientKind),
}

/// The menu rows' ids and probes, one for each option.
const NOTES_ROWS: [&str; 3] = [
    "settings-mcp-notes-off",
    "settings-mcp-notes-read",
    "settings-mcp-notes-write",
];
const ASK_ROWS: [&str; 3] = [
    "settings-mcp-ask-tell",
    "settings-mcp-ask-crucial",
    "settings-mcp-ask-every",
];
const WAY_ROWS: [&str; 2] = ["settings-mcp-way-command", "settings-mcp-way-mcp"];

pub struct LocalAiSettings {
    mcp: Entity<McpBridge>,
    tag_field: Entity<TextField>,
    tag_error: Option<&'static str>,
    /// The AI tag a first Enter asked about, since it shares notes that
    /// already carry it; a second Enter on the same name saves it.
    tag_asked: Option<String>,
    clients: Vec<DetectedClient>,
    client_notice: Option<String>,
    client_error: Option<String>,
    /// Whether the `flumen` command is installed beside this Flumen.
    command_ready: bool,
    /// The project picker open for an app.
    project_picker: Option<(ClientKind, Entity<Picker>)>,
    /// The change in Recent AI changes whose lines show.
    opened_change: Option<u64>,
    /// Whether Recent AI changes lists all it keeps, not the newest few.
    all_changes: bool,
    /// The dropdown whose menu is open, and where it opened.
    choice_menu: Option<(Choice, Point<Pixels>)>,
    _subscriptions: Vec<Subscription>,
}

impl LocalAiSettings {
    pub fn new(
        mcp: Entity<McpBridge>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> LocalAiSettings {
        let initial_tag = mcp.read(cx).settings().allowlist_tag.clone();
        let tag_field = cx.new(|cx| {
            let mut field = TextField::new("ai", cx).compact();
            field.set_text(&initial_tag, cx);
            field
        });
        let subscriptions = vec![
            // A publish that finished changes what the apps hold.
            cx.observe(&mcp, |this, _, cx| {
                this.redetect(cx);
                cx.notify();
            }),
            cx.subscribe_in(&tag_field, window, |this, _, _: &Submitted, _, cx| {
                this.apply_tag(cx);
            }),
            // The line on the notes a new tag would share follows typing.
            cx.observe(&tag_field, |_, _, cx| cx.notify()),
        ];
        let clients = detect_clients(&mcp_command(), mcp.read(cx).settings());
        LocalAiSettings {
            mcp,
            tag_field,
            tag_error: None,
            tag_asked: None,
            clients,
            client_notice: None,
            client_error: None,
            command_ready: super::connect::flumen_command().is_some(),
            project_picker: None,
            opened_change: None,
            all_changes: false,
            choice_menu: None,
            _subscriptions: subscriptions,
        }
    }

    /// Opens `choice`'s menu at the click, or closes it when it is open.
    fn toggle_choice(&mut self, choice: Choice, event: &ClickEvent, cx: &mut Context<Self>) {
        self.choice_menu = match self.choice_menu {
            Some((open, _)) if open == choice => None,
            _ => Some((choice, event.position())),
        };
        cx.notify();
    }

    /// The open dropdown's menu: its options, the one in use checked.
    fn choice_menu_element(
        &self,
        choice: Choice,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::context_menu::{MenuRow, menu};
        let theme = *cx.global::<Theme>();
        let settings = self.mcp.read(cx).settings().clone();
        let rows: Vec<MenuRow<Self>> = match choice {
            Choice::Notes => NotesAccess::ALL
                .into_iter()
                .zip(NOTES_ROWS)
                .map(|(each, id)| {
                    MenuRow::new(id, each.label(), move |this: &mut Self, _, cx| {
                        this.set_notes_access(each, cx)
                    })
                    .checked(each == settings.notes_access)
                })
                .collect(),
            Choice::Ask => AskLevel::ALL
                .into_iter()
                .zip(ASK_ROWS)
                .map(|(each, id)| {
                    MenuRow::new(id, each.label(), move |this: &mut Self, _, cx| {
                        this.set_ask_level(each, cx)
                    })
                    .checked(each == settings.ask_level)
                })
                .collect(),
            Choice::Way(kind) => {
                let way = self.way_for(kind, cx);
                kind.ways()
                    .iter()
                    .copied()
                    .map(|each| {
                        let (id, label) = match each {
                            WayIn::Command => (WAY_ROWS[0], tx("Command")),
                            WayIn::Mcp => (WAY_ROWS[1], "MCP"),
                        };
                        MenuRow::new(id, label, move |this: &mut Self, _, cx| {
                            if this.way_for(kind, cx) != each {
                                this.set_way(kind, each, cx)
                            }
                        })
                        .enabled(each == WayIn::Mcp || self.command_ready)
                        .checked(each == way)
                    })
                    .collect()
            }
        };
        menu(
            "settings-mcp-choice",
            tr("Options"),
            at,
            rows,
            &theme,
            |this: &mut Self, cx| {
                this.choice_menu = None;
                cx.notify();
            },
            cx,
        )
    }

    fn redetect(&mut self, cx: &App) {
        self.clients = detect_clients(&mcp_command(), self.mcp.read(cx).settings());
    }

    /// True while the allowlist tag text field has focus so `Escape` stays in
    /// the field instead of closing Settings.
    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        self.mcp.read(cx).settings().enabled && self.tag_field.focus_handle(cx).is_focused(window)
    }

    /// Turning Local AI on lets connected apps reach Flumen and offers to
    /// connect the ones found. Turning it off also takes Flumen out of every
    /// app's config, so nothing is left registered while it is off.
    fn toggle_enabled(&mut self, cx: &mut Context<Self>) {
        let turning_off = self.mcp.read(cx).settings().enabled;
        if turning_off {
            // Off takes Flumen out of every app, so nothing is left set up.
            let registered: Vec<ClientKind> = self
                .clients
                .iter()
                .filter(|c| {
                    matches!(
                        c.status,
                        ClientStatus::Connected | ClientStatus::NeedsUpdate
                    )
                })
                .map(|c| c.kind)
                .collect();
            self.mcp
                .update(cx, |bridge, cx| bridge.disconnect_apps(&registered, cx));
            let names: Vec<&str> = registered.iter().map(|k| k.name()).collect();
            self.client_notice = (!names.is_empty()).then(|| {
                trf!(
                    "Removed Flumen from {apps}.",
                    apps = names.join(trc("list separator", ", "))
                )
            });
        } else {
            self.client_notice = None;
        }
        self.client_error = None;
        self.mcp.update(cx, |bridge, cx| {
            let mut next = bridge.settings().clone();
            next.enabled = !next.enabled;
            bridge.update_settings(next, cx);
        });
        self.redetect(cx);
        cx.notify();
    }

    fn set_notes_access(&mut self, access: NotesAccess, cx: &mut Context<Self>) {
        self.mcp.update(cx, |bridge, cx| {
            let mut next = bridge.settings().clone();
            next.notes_access = access;
            bridge.update_settings(next, cx);
        });
    }

    fn set_ask_level(&mut self, level: AskLevel, cx: &mut Context<Self>) {
        self.mcp.update(cx, |bridge, cx| {
            let mut next = bridge.settings().clone();
            next.ask_level = level;
            bridge.update_settings(next, cx);
        });
    }

    fn toggle_tasks(&mut self, cx: &mut Context<Self>) {
        self.mcp.update(cx, |bridge, cx| {
            let mut next = bridge.settings().clone();
            next.allow_tasks = !next.allow_tasks;
            bridge.update_settings(next, cx);
        });
    }

    fn toggle_trash(&mut self, cx: &mut Context<Self>) {
        self.mcp.update(cx, |bridge, cx| {
            let mut next = bridge.settings().clone();
            next.allow_trash = !next.allow_trash;
            bridge.update_settings(next, cx);
        });
    }

    fn toggle_timer(&mut self, cx: &mut Context<Self>) {
        self.mcp.update(cx, |bridge, cx| {
            let mut next = bridge.settings().clone();
            next.allow_timer = !next.allow_timer;
            bridge.update_settings(next, cx);
        });
    }

    fn apply_tag(&mut self, cx: &mut Context<Self>) {
        if !self.mcp.read(cx).settings().enabled {
            return;
        }
        let raw = self.tag_field.read(cx).text().to_owned();
        let Some(parsed) = parse_allowlist_tag(&raw) else {
            self.tag_error = Some(tr("Enter a tag name of 1 to 40 characters."));
            cx.notify();
            return;
        };
        let clean = parsed.as_str().to_owned();
        self.tag_error = None;
        // A name other notes carry shares them as the AI tag moves onto
        // it: the first Enter asks, the second saves.
        let joining = self
            .mcp
            .read(cx)
            .library()
            .read(cx)
            .notes_joining_ai_tag(&clean);
        if joining > 0 && self.tag_asked.as_deref() != Some(clean.as_str()) {
            self.tag_asked = Some(clean);
            cx.notify();
            return;
        }
        self.tag_asked = None;
        self.tag_field.update(cx, |f, cx| f.set_text(&clean, cx));
        self.mcp.update(cx, |bridge, cx| {
            let mut next = bridge.settings().clone();
            next.allowlist_tag = clean;
            bridge.update_settings(next, cx);
        });
    }

    fn refresh_clients(&mut self, cx: &mut Context<Self>) {
        self.command_ready = super::connect::flumen_command().is_some();
        self.redetect(cx);
        self.client_notice = None;
        self.client_error = None;
        cx.notify();
    }

    /// The way in `kind` gets now: the one Settings picks, else its
    /// default, and MCP when the command it needs isn't installed.
    fn way_for(&self, kind: ClientKind, cx: &App) -> WayIn {
        let way = wanted_way(kind, self.mcp.read(cx).settings());
        match (way, self.command_ready) {
            (WayIn::Command, false) if kind.ways().contains(&WayIn::Mcp) => WayIn::Mcp,
            _ => way,
        }
    }

    /// Changes one app's connection settings, and its files when connected.
    fn edit_connection(
        &mut self,
        kind: ClientKind,
        edit: impl FnOnce(&mut ConnectionSettings),
        cx: &mut Context<Self>,
    ) {
        self.mcp.update(cx, |bridge, cx| {
            let mut next = bridge.settings().clone();
            let connection = next.connections.entry(kind.key().to_owned()).or_default();
            edit(connection);
            if *connection == ConnectionSettings::default() {
                next.connections.remove(kind.key());
            }
            bridge.update_settings(next, cx);
        });
    }

    /// Switches `kind` to `way`; a connected app is set up again, and the
    /// other way's files are removed.
    fn set_way(&mut self, kind: ClientKind, way: WayIn, cx: &mut Context<Self>) {
        self.edit_connection(
            kind,
            |c| c.way = (way != kind.default_way()).then_some(way),
            cx,
        );
        let connected = self
            .mcp
            .read(cx)
            .settings()
            .connected
            .contains_key(kind.key());
        if connected {
            self.mcp
                .update(cx, |bridge, cx| bridge.connect_app(kind, way, cx));
        }
        self.redetect(cx);
        cx.notify();
    }

    fn toggle_strict(&mut self, kind: ClientKind, cx: &mut Context<Self>) {
        self.edit_connection(kind, |c| c.strict = !c.strict, cx);
    }

    /// Gives a strict app the project its first call asked for.
    fn allow_asked_project(&mut self, kind: ClientKind, cx: &mut Context<Self>) {
        self.edit_connection(
            kind,
            |c| {
                if c.project.is_none() {
                    c.project = c.asks.take();
                }
            },
            cx,
        );
    }

    fn open_project_picker(
        &mut self,
        kind: ClientKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mcp = self.mcp.clone();
        let picker = cx.new(|cx| {
            Picker::new(
                tr("Find a folder"),
                tr("No shared folder matches."),
                ("settings-mcp-project-field", "settings-mcp-project-item"),
                move |query, cx| {
                    let bridge = mcp.read(cx);
                    let current = bridge
                        .settings()
                        .connections
                        .get(kind.key())
                        .and_then(|c| c.project.clone());
                    let query = query.trim().to_lowercase();
                    let mut rows = vec![PickRow {
                        key: PickKey::Command(0),
                        title: tr(FROM_REPO).into(),
                        detail: Some(
                            tr("A folder in a top-level folder, named like the app’s folder")
                                .into(),
                        ),
                        checked: current.is_none(),
                    }];
                    for (ix, path) in project_paths(bridge, cx).into_iter().enumerate() {
                        if !query.is_empty() && !path.to_lowercase().contains(&query) {
                            continue;
                        }
                        let checked = current
                            .as_deref()
                            .is_some_and(|c| c.eq_ignore_ascii_case(&path));
                        rows.push(PickRow {
                            key: PickKey::Command(ix + 1),
                            title: path.into(),
                            detail: None,
                            checked,
                        });
                    }
                    rows
                },
                window,
                cx,
            )
            .wide(340.)
        });
        cx.subscribe(&picker, move |this, _, picked: &Picked, cx| {
            if let PickKey::Command(ix) = picked.key {
                let path = match ix {
                    0 => None,
                    ix => project_paths(this.mcp.read(cx), cx).get(ix - 1).cloned(),
                };
                this.edit_connection(
                    kind,
                    |c| {
                        c.project = path;
                        c.asks = None;
                    },
                    cx,
                );
            }
            this.project_picker = None;
            cx.notify();
        })
        .detach();
        cx.subscribe(&picker, |this, _, _: &Dismissed, cx| {
            this.project_picker = None;
            cx.notify();
        })
        .detach();
        self.project_picker = Some((kind, picker));
        cx.notify();
    }

    fn connect_one(&mut self, kind: ClientKind, cx: &mut Context<Self>) {
        let Some(client) = self.clients.iter().find(|c| c.kind == kind).cloned() else {
            return;
        };
        let way = self.way_for(kind, cx);
        self.mcp
            .update(cx, |bridge, cx| bridge.connect_app(kind, way, cx));
        self.client_error = None;
        self.client_notice = Some(trf!(
            "Connected {app}. {restart}",
            app = kind.name(),
            restart = client.restart_hint()
        ));
        cx.notify();
    }

    fn disconnect_one(&mut self, kind: ClientKind, cx: &mut Context<Self>) {
        self.mcp
            .update(cx, |bridge, cx| bridge.disconnect_apps(&[kind], cx));
        self.redetect(cx);
        self.client_error = None;
        self.client_notice = Some(trf!("Disconnected {app}.", app = kind.name()));
        cx.notify();
    }

    fn connect_all(&mut self, cx: &mut Context<Self>) {
        let targets: Vec<ClientKind> = self
            .clients
            .iter()
            .filter(|c| {
                matches!(
                    c.status,
                    ClientStatus::NotConnected | ClientStatus::NeedsUpdate
                )
            })
            .map(|c| c.kind)
            .collect();
        for kind in &targets {
            let way = self.way_for(*kind, cx);
            self.mcp
                .update(cx, |bridge, cx| bridge.connect_app(*kind, way, cx));
        }
        let names: Vec<&str> = targets.iter().map(|k| k.name()).collect();
        let chat = targets.contains(&ClientKind::ClaudeDesktop);
        self.client_error = None;
        self.client_notice = (!names.is_empty()).then(|| {
            let apps = names.join(trc("list separator", ", "));
            match chat {
                true => trf!(
                    "Connected {apps}. Restart those apps (or open a new thread) to use Flumen. Quit the Claude app from the tray and reopen it to use Flumen in Chat.",
                    apps = apps
                ),
                false => trf!(
                    "Connected {apps}. Restart those apps (or open a new thread) to use Flumen.",
                    apps = apps
                ),
            }
        });
        cx.notify();
    }
}

/// The folders an app's project can be, by the one rule the rest of
/// Flumen uses (`Library::ai_project_folders`), by path.
fn project_paths(bridge: &McpBridge, cx: &App) -> Vec<String> {
    let lib = bridge.library().read(cx);
    let scope = AiScope::new(bridge.settings().allowlist_tag.clone());
    lib.ai_project_folders(&scope)
        .into_iter()
        .filter_map(|id| lib.ai_folder_path(id, &scope))
        .collect()
}

/// A row with its line under the name. While `dim`, only its control
/// fades, as the design's disabled controls do; the words stay.
fn row(
    title: &'static str,
    detail: AnyElement,
    control: impl IntoElement,
    dim: bool,
) -> AnyElement {
    setting_row(title, Some(detail), faded(control, dim)).into_any_element()
}

/// A control at the design's disabled 42%, while `dim`.
fn faded(control: impl IntoElement, dim: bool) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .when(dim, |control| control.opacity(0.42))
        .child(control)
}

/// Settings' one button, here at one width so a column of them lines up.
fn row_button(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    muted: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let (hover, text) = (theme.hover, theme.text);
    // A muted one brightens on hover; its frame's own hover would only
    // change the fill.
    button_frame(
        keys::tab_stop(div().id(id), Role::Button, label, theme),
        !muted,
        theme,
    )
    .min_w(px(88.))
    .when(muted, |button| {
        button.hover(move |s| s.bg(hover).text_color(text))
    })
    .child(label)
}

fn icon_button(
    id: &'static str,
    glyph: crate::editor::icons::Glyph,
    label: &'static str,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    crate::ui::icon_button(id, glyph, label, crate::ui::H, crate::ui::Lit::Off, theme)
        .tooltip(crate::key_sheet::tooltip(label, &[]))
}

/// A line under the rows: a problem, or what the last connect did.
/// What saving `typed` as the AI tag would share besides what is shared
/// now: the notes that carry a tag of that name already, as the AI tag
/// moves onto it. `None` when there are none.
fn joining_line<P: flumen_model::Persist>(
    library: &flumen_model::Library<P>,
    typed: &str,
) -> Option<String> {
    let count = library.notes_joining_ai_tag(typed);
    let name = parse_allowlist_tag(typed)?;
    match count {
        0 => None,
        n => Some(trn!(
            "{count} note already has #{tag} and will be shared when you save.",
            "{count} notes already have #{tag} and will be shared when you save.",
            n,
            tag = name.as_str()
        )),
    }
}

/// How many changes Recent AI changes lists before **Show all**.
const RECENT_SHOWN: usize = 5;

impl LocalAiSettings {
    /// Recent AI changes, where the apps' changes to Preferences, Skills,
    /// and each project's Index are listed, newest first: a row each, its
    /// app, time, and summary in the tooltip, its lines on **Show**, and
    /// **Undo**, which puts the note back as it was before.
    fn recent_changes(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bridge = self.mcp.read(cx);
        if !bridge.settings().enabled {
            return None;
        }
        let total = bridge.changes.list().count();
        let shown = match self.all_changes {
            true => total,
            false => RECENT_SHOWN,
        };
        let changes: Vec<super::changes::Change> =
            bridge.changes.list().take(shown).cloned().collect();
        let said = bridge.undo_said.clone();
        let unsaved = bridge.changes.unsaved().map(str::to_owned);
        if changes.is_empty() && said.is_none() {
            return None;
        }
        let now = crate::clock::Clock::now(cx);
        let mut rows: Vec<AnyElement> = vec![];
        for (idx, change) in changes.iter().enumerate() {
            let id = change.id;
            let open = self.opened_change == Some(id);
            let when = crate::tabs::history::version_label_in_sentence(change.at, now);
            let when = match change.confirmed {
                true => trf!("{when}, confirmed in chat", when = when),
                false => when,
            };
            let short = trf!(
                "{app}, {when}: {summary}",
                app = change.app,
                when = when,
                summary = change.summary
            );
            let long = trf!(
                "{app} {what} ({when}): {summary}. These notes become the AI apps’ instructions and skills. Undo puts the note back as it was just before, as History’s restore does.",
                app = change.app,
                what = change.what,
                when = when,
                summary = change.summary
            );
            let show = row_button(
                ("settings-mcp-change-show", idx),
                if open { tr("Close") } else { tr("Show") },
                true,
                theme,
            )
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.opened_change = match this.opened_change == Some(id) {
                    true => None,
                    false => Some(id),
                };
                cx.notify();
            }));
            let undo = match change.undone {
                true => row_button(("settings-mcp-change-undo", idx), tr("Undone"), true, theme),
                false => row_button(("settings-mcp-change-undo", idx), tr("Undo"), true, theme)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mcp.update(cx, |bridge, cx| {
                            bridge.undo_changes(vec![id], |_, _| {}, cx)
                        });
                    })),
            };
            let title = match change.undone {
                true => trf!("{path} (undone)", path = change.path),
                false => change.path.clone(),
            };
            rows.push(
                setting_row(
                    div().child(title),
                    Some(detail_tip(
                        ("settings-mcp-change-detail", idx),
                        short,
                        long,
                        theme,
                    )),
                    div().flex().flex_none().gap(px(8.)).child(show).child(undo),
                )
                .into_any_element(),
            );
            if open {
                rows.push(
                    div()
                        .px(px(16.))
                        .pt(px(8.))
                        .child(change_lines(idx, change, theme))
                        .into_any_element(),
                );
            }
        }
        if total > RECENT_SHOWN {
            let label = match self.all_changes {
                true => tr("Show fewer"),
                false => tr("Show all"),
            };
            let more = row_button("settings-mcp-changes-all", label, true, theme)
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.all_changes = !this.all_changes;
                    cx.notify();
                }));
            rows.push(
                setting_row(
                    div().child(trf!(
                        "{shown} of {total} shown",
                        shown = shown.min(total),
                        total = total
                    )),
                    None,
                    more,
                )
                .into_any_element(),
            );
        }
        let mut group = div()
            .flex()
            .flex_col()
            .child(group_heading(tr("Recent AI changes"), theme))
            .child(group_box(rows, theme));
        if let Some((text, note)) = said {
            group = group.child(message(text, true, theme));
            if let Some(note) = note {
                let history = row_button(
                    "settings-mcp-change-history",
                    tr("Open History"),
                    false,
                    theme,
                )
                .cursor_pointer()
                .on_click(move |_, window, cx| {
                    window.dispatch_action(Box::new(crate::shell::OpenHistory(note)), cx);
                });
                group = group.child(div().pt(px(8.)).child(history));
            }
        }
        if let Some(why) = unsaved {
            group = group.child(message(
                trf!(
                    "Flumen couldn’t save this list ({why}); it lasts until Flumen closes.",
                    why = why
                ),
                true,
                theme,
            ));
        }
        Some(group.child(group_rule(theme)).into_any_element())
    }
}

/// The lines of `change`: each one it added or removed, with one line
/// around each run.
fn change_lines(idx: usize, change: &super::changes::Change, theme: &Theme) -> AnyElement {
    let line = |text: String| {
        div()
            .text_size(px(crate::ui::TEXT_SM))
            .text_color(theme.ink_3)
            .child(text)
    };
    let mut col = div().flex().flex_col().gap(px(6.)).pb(px(8.));
    col = col.child(line(format!("{} {}.", change.app, change.what)));
    if !change.lines.is_empty() {
        let rows = change.lines.iter().map(|(side, text)| {
            let (mark, color) = match side {
                super::shared::Side::Same => (" ", theme.ink_3),
                super::shared::Side::Removed => ("\u{2212}", theme.warning_text),
                super::shared::Side::Added => ("+", theme.accent),
            };
            div()
                .flex()
                .gap(px(6.))
                .text_color(color)
                .child(div().flex_none().w(px(10.)).child(mark))
                .child(div().flex_1().min_w_0().child(text.clone()))
        });
        col = col.child(
            div()
                .id(("settings-mcp-change-lines", idx))
                .max_h(px(260.))
                .overflow_y_scroll()
                .rounded(px(crate::ui::R2))
                .border_1()
                .border_color(theme.line)
                .bg(theme.well_2)
                .px(px(8.))
                .py(px(6.))
                .font_family(crate::platform::MONO_FONT)
                .text_size(px(12.))
                .line_height(gpui::relative(1.4))
                .children(rows),
        );
    }
    nested(col, false, false, theme)
}

fn message(text: impl Into<SharedString>, problem: bool, theme: &Theme) -> AnyElement {
    div()
        .mt(px(10.))
        .px(px(10.))
        .py(px(7.))
        .rounded(px(crate::ui::R2))
        .text_size(px(crate::ui::TEXT_SM))
        .map(|line| match problem {
            true => line.bg(theme.warning).text_color(theme.warning_text),
            false => line.bg(theme.accent_soft).text_color(theme.ink),
        })
        .child(text.into())
        .into_any_element()
}

impl Render for LocalAiSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let (settings, listening, error) = {
            let bridge = self.mcp.read(cx);
            (
                bridge.settings().clone(),
                bridge.is_listening(),
                bridge.last_error(),
            )
        };
        let enabled = settings.enabled;
        let tag = settings.allowlist_tag.clone();

        // 1. Master switch.
        let master_switch = keys::tab_stop(
            div().id("settings-mcp-enabled"),
            Role::Switch,
            tr("Enable Local AI (MCP)"),
            &theme,
        )
        .aria_toggled(if enabled {
            Toggled::True
        } else {
            Toggled::False
        })
        .relative()
        .flex_none()
        .child(probe("settings-mcp-enabled", 0))
        .child(crate::focus_page::switch(enabled, &theme))
        .cursor_pointer()
        .on_click(cx.listener(|this, _, _, cx| this.toggle_enabled(cx)));

        let master_detail = if enabled && listening {
            tr("Listening on a user-private local pipe. No network ports open.")
        } else if enabled {
            tr("Enabled. Waiting for local pipe server.")
        } else {
            tr("Off by default with zero background threads. Lets local AI apps talk to Flumen.")
        };

        // 2. Notes access as a dropdown (Off / Read only / Read &
        // Edit/Create).
        let notes_open = matches!(self.choice_menu, Some((Choice::Notes, _)));
        let notes_group = dropdown(
            keys::disabled(
                keys::tab_stop(
                    div().id("settings-mcp-notes"),
                    Role::Button,
                    trf!(
                        "AI note access, {access}",
                        access = settings.notes_access.label()
                    ),
                    &theme,
                ),
                !enabled,
            ),
            settings.notes_access.label(),
            notes_open,
            enabled,
            &theme,
        )
        .aria_expanded(notes_open)
        .child(probe("settings-mcp-notes", 0))
        .when(enabled, |el| {
            el.on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                this.toggle_choice(Choice::Notes, event, cx)
            }))
        });

        // 2a. When a change to the notes Connect copies asks first: only
        // with Read & Edit/Create.
        let can_ask = enabled && settings.notes_access.can_write();
        let ask_open = matches!(self.choice_menu, Some((Choice::Ask, _)));
        let ask_group = dropdown(
            keys::disabled(
                keys::tab_stop(
                    div().id("settings-mcp-ask"),
                    Role::Button,
                    trf!(
                        "AI changes to shared notes, {level}",
                        level = settings.ask_level.label()
                    ),
                    &theme,
                ),
                !can_ask,
            ),
            settings.ask_level.label(),
            ask_open,
            can_ask,
            &theme,
        )
        .aria_expanded(ask_open)
        .child(probe("settings-mcp-ask", 0))
        .when(can_ask, |el| {
            el.on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                this.toggle_choice(Choice::Ask, event, cx)
            }))
        });

        // 2b. Trash switch: only with Read & Edit/Create.
        let can_trash = enabled && settings.notes_access.can_write();
        let trash_on = can_trash && settings.allow_trash;
        let trash_switch = keys::disabled(
            keys::tab_stop(
                div().id("settings-mcp-trash"),
                Role::Switch,
                tr("Let AI apps move notes to the Trash and back"),
                &theme,
            ),
            !can_trash,
        )
        .aria_toggled(if trash_on {
            Toggled::True
        } else {
            Toggled::False
        })
        .relative()
        .flex_none()
        .child(probe("settings-mcp-trash", 0))
        .child(crate::focus_page::switch(trash_on, &theme))
        .when(can_trash, |el| {
            el.on_click(cx.listener(|this, _, _, cx| this.toggle_trash(cx)))
        });

        // 3. Allowlist tag field + Save button.
        let apply_btn = button_frame(
            keys::disabled(
                keys::tab_stop(
                    div().id("settings-mcp-tag-apply"),
                    Role::Button,
                    tr("Save"),
                    &theme,
                ),
                !enabled,
            ),
            enabled,
            &theme,
        )
        .child(probe("settings-mcp-tag-apply", 0))
        .child(tr("Save"))
        .when(enabled, |el| {
            el.on_click(cx.listener(|this, _, _, cx| this.apply_tag(cx)))
        });
        let tag_box: AnyElement = if enabled {
            div()
                .w(px(128.))
                .relative()
                .child(self.tag_field.clone())
                .child(probe("settings-mcp-tag", 0))
                .into_any_element()
        } else {
            div()
                .w(px(128.))
                .h(px(crate::ui::H))
                .px(px(8.))
                .rounded(px(crate::ui::R2))
                .border_1()
                .border_color(theme.line_2)
                .flex()
                .items_center()
                .text_size(px(crate::ui::TEXT))
                .text_color(theme.ink_3)
                .child(tag.clone())
                .into_any_element()
        };
        let tag_control = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(crate::ui::TEXT))
                    .text_color(theme.ink_3)
                    .child("#"),
            )
            .child(tag_box)
            .child(apply_btn);

        // 4. Tasks switch.
        let tasks_switch = keys::disabled(
            keys::tab_stop(
                div().id("settings-mcp-tasks"),
                Role::Switch,
                tr("Allow Tasks access"),
                &theme,
            ),
            !enabled,
        )
        .aria_toggled(if enabled && settings.allow_tasks {
            Toggled::True
        } else {
            Toggled::False
        })
        .relative()
        .flex_none()
        .child(probe("settings-mcp-tasks", 0))
        .child(crate::focus_page::switch(
            enabled && settings.allow_tasks,
            &theme,
        ))
        .when(enabled, |el| {
            el.on_click(cx.listener(|this, _, _, cx| this.toggle_tasks(cx)))
        });

        // 5. Focus timer switch.
        let timer_switch = keys::disabled(
            keys::tab_stop(
                div().id("settings-mcp-timer"),
                Role::Switch,
                tr("Allow Focus timer access"),
                &theme,
            ),
            !enabled,
        )
        .aria_toggled(if enabled && settings.allow_timer {
            Toggled::True
        } else {
            Toggled::False
        })
        .relative()
        .flex_none()
        .child(probe("settings-mcp-timer", 0))
        .child(crate::focus_page::switch(
            enabled && settings.allow_timer,
            &theme,
        ))
        .when(enabled, |el| {
            el.on_click(cx.listener(|this, _, _, cx| this.toggle_timer(cx)))
        });

        // 6. Connected AI apps, a group whose heading carries its actions.
        let pending_count = self
            .clients
            .iter()
            .filter(|c| {
                matches!(
                    c.status,
                    ClientStatus::NotConnected | ClientStatus::NeedsUpdate
                )
            })
            .count();

        let mut header_actions = div().flex().items_center().gap(px(6.)).flex_none();
        if pending_count >= 2 {
            header_actions = header_actions.child(
                row_button("settings-mcp-connect-all", tr("Connect all"), false, &theme)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.connect_all(cx))),
            );
        }
        header_actions = header_actions.child(
            icon_button(
                "settings-mcp-refresh",
                crate::editor::icons::RESTART,
                tr("Refresh detected AI apps"),
                &theme,
            )
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.refresh_clients(cx))),
        );

        let apps_header = div()
            .flex()
            .items_end()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(group_heading(tr("Connected AI apps"), &theme))
                    .child(detail_tip(
                        "settings-mcp-apps-detail",
                        tr("Detected on this PC. One click adds Flumen, other servers untouched."),
                        tr("Detected on this PC. One click registers Flumen safely without touching other servers."),
                        &theme,
                    )),
            )
            .child(header_actions);

        let mut client_rows: Vec<AnyElement> = Vec::new();
        let clients = self.clients.clone();
        for (idx, client) in clients.iter().enumerate() {
            let kind = client.kind;
            let connected = matches!(client.status, ClientStatus::Connected);
            let set_up = settings.connected.contains_key(kind.key());
            let problem = matches!(client.status, ClientStatus::ConfigError(_));
            // The way it uses when set up, else the one Connect would give it.
            let way = if set_up {
                client.way
            } else {
                self.way_for(kind, cx)
            };
            let way_word = match way {
                WayIn::Command => tr("Command"),
                WayIn::Mcp => "MCP",
            };
            let detail: SharedString = match &client.status {
                ClientStatus::Connected | ClientStatus::NotConnected => trf!(
                    "{way} \u{b7} {detail}",
                    way = way_word,
                    detail = client.detail()
                )
                .into(),
                ClientStatus::NeedsUpdate => trf!(
                    "Needs an update \u{b7} {way} \u{b7} {detail}",
                    way = way_word,
                    detail = client.detail()
                )
                .into(),
                ClientStatus::ConfigError(msg) => msg.clone().into(),
            };
            let (hover, danger) = (theme.hover, theme.danger);
            let action_el: AnyElement = match &client.status {
                ClientStatus::Connected => row_button(
                    ("settings-mcp-disconnect", idx),
                    tr("Disconnect"),
                    true,
                    &theme,
                )
                .hover(move |s| s.bg(hover).text_color(danger))
                .child(probe("settings-mcp-disconnect", idx))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.disconnect_one(kind, cx);
                }))
                .into_any_element(),
                ClientStatus::NotConnected => {
                    row_button(("settings-mcp-connect", idx), tr("Connect"), false, &theme)
                        .child(probe("settings-mcp-connect", idx))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.connect_one(kind, cx);
                        }))
                        .into_any_element()
                }
                ClientStatus::NeedsUpdate => {
                    row_button(("settings-mcp-update", idx), tr("Update"), false, &theme)
                        .child(probe("settings-mcp-update", idx))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.connect_one(kind, cx);
                        }))
                        .into_any_element()
                }
                ClientStatus::ConfigError(_) => div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .min_w(px(88.))
                    .h(px(crate::ui::H))
                    .px(px(12.))
                    .rounded(px(crate::ui::R2))
                    .bg(theme.warning)
                    .text_size(px(crate::ui::TEXT_SM))
                    .text_color(theme.warning_text)
                    .child(tr("Fix config"))
                    .into_any_element(),
            };
            // The way-in switch, for an app that can use both.
            let ways = kind.ways();
            let mut way_switch = None;
            if ways.len() > 1 {
                let label = match way {
                    WayIn::Command => tr("Command"),
                    WayIn::Mcp => "MCP",
                };
                let open = matches!(self.choice_menu, Some((Choice::Way(k), _)) if k == kind);
                way_switch = Some(
                    dropdown(
                        keys::disabled(
                            keys::tab_stop(
                                div().id(("settings-mcp-way", idx)),
                                Role::Button,
                                trf!("Way in, {label}", label = label),
                                &theme,
                            ),
                            !enabled,
                        ),
                        label,
                        open,
                        enabled,
                        &theme,
                    )
                    .min_w(px(118.))
                    .aria_expanded(open)
                    .when(enabled, |el| {
                        el.on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                            this.toggle_choice(Choice::Way(kind), event, cx)
                        }))
                    }),
                );
            }
            let controls = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .children(way_switch)
                .child(action_el);

            let title_line = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(kind.name())
                .when(connected, |line| {
                    line.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_size(px(crate::ui::TEXT_XS))
                            .text_color(theme.ink_3)
                            .child(div().size(px(6.)).rounded_full().bg(theme.ok))
                            .child(tr("Connected")),
                    )
                });
            let lines = div()
                .flex()
                .flex_col()
                .child(
                    detail_text(detail, &theme)
                        .max_w_full()
                        .truncate()
                        .when(problem, |line| line.text_color(theme.warning_text)),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .truncate()
                        .text_color(theme.ink_3)
                        .child(client.files_for(way)),
                );
            client_rows.push(
                setting_row(title_line, Some(lines.into_any_element()), controls)
                    .into_any_element(),
            );

            // A set-up app's project and Strict, nested under it.
            if !set_up {
                continue;
            }
            let connection = settings
                .connections
                .get(kind.key())
                .cloned()
                .unwrap_or_default();
            let project_label: SharedString = connection
                .project
                .clone()
                .unwrap_or_else(|| tr(FROM_REPO).to_owned())
                .into();
            let picker_open = self
                .project_picker
                .as_ref()
                .filter(|(open, _)| *open == kind)
                .map(|(_, picker)| picker.clone());
            let project_button = button_frame(
                keys::tab_stop(
                    div().id(("settings-mcp-project", idx)),
                    Role::Button,
                    tr("Project folder"),
                    &theme,
                ),
                true,
                &theme,
            )
            .max_w(px(260.))
            .child(div().truncate().child(project_label))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_project_picker(kind, window, cx);
            }));
            let mut project_control = div().relative().flex_none().child(project_button);
            if let Some(picker) = picker_open {
                project_control = project_control.child(popup_frame(
                    picker.into_any_element(),
                    Anchor::TopRight,
                    &theme,
                    cx,
                    |this: &mut LocalAiSettings, _, cx| {
                        this.project_picker = None;
                        cx.notify();
                    },
                ));
            }
            client_rows.push(nested(
                setting_row(
                    tr("Project"),
                    Some(detail_tip(
                        ("settings-mcp-project-detail", idx),
                        tr("New notes go here; browse and search start here."),
                        tr("The folder this app works in. New notes go there, and browse and search start there. From the repo folder name: the shared folder named like the folder the app works in, such as Projects/Flumen for a repo named Flumen."),
                        &theme,
                    )),
                    project_control,
                ),
                false,
                true,
                &theme,
            ));
            let strict_switch = keys::tab_stop(
                div().id(("settings-mcp-strict", idx)),
                Role::Switch,
                tr("Strict: nothing outside the project"),
                &theme,
            )
            .aria_toggled(if connection.strict {
                Toggled::True
            } else {
                Toggled::False
            })
            .relative()
            .flex_none()
            .child(crate::focus_page::switch(connection.strict, &theme))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_strict(kind, cx)));
            // Its commands carry no connection code, so while any app is
            // strict they get the most restrictive scope.
            let unproven = way == WayIn::Command && client.files.code_env.is_none();
            let strict_detail = match unproven && settings.any_strict() {
                true => detail_tip(
                    ("settings-mcp-strict-detail", idx),
                    tr("Sees nothing while any app is Strict. Use MCP for it."),
                    tr("Flumen tells apps apart by a code Connect writes into each app’s own config. This app’s commands have no place for one, so Flumen can’t tell them from another program that names this app. While any app is Strict, a call that can’t prove its app sees nothing. Switch this app to MCP to give it its project."),
                    &theme,
                ),
                false if connection.strict && connection.project.is_none() => detail_text(
                    tr("Sees nothing until you allow the project its first call asks for, or pick one."),
                    &theme,
                )
                .into_any_element(),
                // Set up before connection codes: it proves nothing until
                // Update writes its code.
                false if settings.adopted.contains(kind.key()) => detail_text(
                    tr("Click Update so its calls carry a code; until then it sees nothing while any app is Strict."),
                    &theme,
                )
                .into_any_element(),
                // Claude Code reads its env when it starts.
                false if way == WayIn::Command && client.files.code_env.is_some() => detail_text(
                    tr("The app sees nothing outside its project. Restart it after connecting, so its commands carry the code."),
                    &theme,
                )
                .into_any_element(),
                false => detail_text(tr("The app sees nothing outside its project."), &theme)
                    .into_any_element(),
            };
            // A strict app with no project asked for its folder's: it sees
            // nothing until the user allows it here.
            let asked = connection
                .asks
                .clone()
                .filter(|_| connection.strict && connection.project.is_none());
            client_rows.push(nested(
                setting_row(tr("Strict"), Some(strict_detail), strict_switch),
                false,
                asked.is_some(),
                &theme,
            ));
            if let Some(asks) = asked {
                let allow = row_button(("settings-mcp-allow", idx), tr("Allow"), false, &theme)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.allow_asked_project(kind, cx);
                    }));
                let other =
                    row_button(("settings-mcp-pick", idx), tr("Pick another"), true, &theme)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_project_picker(kind, window, cx);
                        }));
                client_rows.push(nested(
                    setting_row(
                        div().child(trf!("{app} asks for {asks}", app = kind.name(), asks = asks)),
                        Some(
                            detail_text(
                                tr("Its first call worked in a folder named like this project. It sees nothing until you choose."),
                                &theme,
                            )
                            .into_any_element(),
                        ),
                        div().flex().flex_none().gap(px(8.)).child(allow).child(other),
                    ),
                    false,
                    false,
                    &theme,
                ));
            }
        }

        let mut container = div()
            .id("settings-local-ai")
            .flex()
            .flex_col()
            .w_full()
            .children(self.recent_changes(&theme, cx))
            .child(group_heading(tr("Connection"), &theme))
            .child(group_box(
                [row(
                    tr("Enable Local AI (MCP)"),
                    if enabled {
                        detail_text(master_detail, &theme).into_any_element()
                    } else {
                        detail_tip(
                            "settings-mcp-enabled-detail",
                            tr("Lets local AI apps talk to Flumen. Off by default."),
                            master_detail,
                            &theme,
                        )
                    },
                    master_switch,
                    false,
                )],
                &theme,
            ));

        if let Some(err) = error {
            container = container.child(message(err, true, &theme));
        }

        container = container
            .child(group_rule(&theme))
            .child(group_heading(tr("Notes"), &theme))
            .child(group_box([row(
                tr("Tagged notes"),
                detail_text(
                    trf!("Only #{tag} notes are visible.", tag = tag),
                    &theme,
                )
                .into_any_element(),
                // A dropdown mutes its own words while disabled.
                notes_group,
                false,
            ),
                setting_row(
                    tr("Changes to Preferences and Skills"),
                    Some(detail_tip(
                        "settings-mcp-ask-detail",
                        tr("Also applies to project Index notes. Decisions happen in the AI app\u{2019}s chat."),
                        tr("Preferences, Skills, and each project’s Index become the AI apps’ instructions. Every change an AI app makes to them is told in its reply and here, with Undo. Ask for crucial ones (a rewrite or delete of lines, a Skill, risky text such as a push to main or a secret, a move or Trash) or every change: the app shows you the change in its chat and goes on only on your yes. The app passes that yes on itself, so the notice and Undo stay the check."),
                        &theme,
                    )),
                    ask_group,
                ).into_any_element(),
                setting_row(
                    tr("Move to Trash"),
                    Some(detail_tip(
                        "settings-mcp-trash-detail",
                        tr("Requires edit access. Permanent deletion is unavailable."),
                        trf!(
                            "Let AI apps move #{tag} notes to the Trash, see them there, and restore them; you can restore them too. Needs Read & Edit/Create.", tag = tag
                        ),
                        &theme,
                    )),
                    faded(trash_switch, !can_trash),
                ).into_any_element(),
            row(
                tr("Allowlist tag"),
                detail_tip(
                    "settings-mcp-tag-detail",
                    tr("Removing this tag revokes access."),
                    trf!(
                        "Notes without #{tag} are completely hidden, even by ID. Removing #{tag} revokes access immediately.", tag = tag
                    ),
                    &theme,
                ),
                tag_control,
                !enabled,
            )], &theme));

        if let Some(msg) = self.tag_error {
            container = container.child(message(msg, true, &theme));
        } else if enabled {
            let typed = self.tag_field.read(cx).text().to_owned();
            if let Some(line) = joining_line(self.mcp.read(cx).library().read(cx), &typed) {
                // Asked once: the line says how to go on.
                let asked = parse_allowlist_tag(&typed)
                    .is_some_and(|t| self.tag_asked.as_deref() == Some(t.as_str()));
                let line = match asked {
                    true => {
                        trf!(
                            "{line} Press Enter again to share them, or type another name.",
                            line = line
                        )
                    }
                    false => line,
                };
                container = container.child(message(line, asked, &theme));
            }
        }

        container = container
            .child(group_rule(&theme))
            .child(group_heading(tr("Other tools"), &theme))
            .child(group_box(
                [
                    row(
                        tr("Tasks"),
                        detail_text(tr("List, create and update tasks."), &theme)
                            .into_any_element(),
                        tasks_switch,
                        !enabled,
                    ),
                    row(
                        tr("Focus timer"),
                        detail_text(tr("Read, start, pause or stop a session."), &theme)
                            .into_any_element(),
                        timer_switch,
                        !enabled,
                    ),
                ],
                &theme,
            ))
            .child(group_rule(&theme))
            .child(apps_header);

        if client_rows.is_empty() {
            container = container.child(
                div()
                    .py(px(12.))
                    .text_size(px(12.))
                    .text_color(theme.ink_3)
                    .child(tr("No supported AI apps detected yet (Claude Code, the Claude app, Codex, Antigravity, Gemini CLI, OpenCode, Pi, Cursor, Windsurf, VS Code Copilot).")),
            );
        } else {
            container = container.child(group_box(client_rows, &theme).mt(px(8.)));
        }

        if !enabled {
            container = container.child(
                div()
                    .mt(px(10.))
                    .text_size(px(12.))
                    .text_color(theme.ink_3)
                    .child(tr(
                        "Turn on Enable Local AI (MCP) above so connected apps can reach Flumen.",
                    )),
            );
        }

        if let Some(notice) = &self.client_notice {
            container = container.child(message(notice.clone(), false, &theme));
        }

        if let Some(err) = &self.client_error {
            container = container.child(message(err.clone(), true, &theme));
        }

        // What the last publish into the apps did: problems, then what it
        // left alone on purpose.
        let (problems, notes) = {
            let report = self.mcp.read(cx).report();
            (report.problems.clone(), report.notes.clone())
        };
        if !problems.is_empty() {
            container = container.child(message(problems.join(" · "), true, &theme));
        }
        if !notes.is_empty() {
            container = container.child(message(notes.join(" · "), false, &theme));
        }

        let menu = self
            .choice_menu
            .map(|(choice, at)| self.choice_menu_element(choice, at, cx));
        container.children(menu)
    }
}

#[cfg(test)]
mod joining_tests {
    use flumen_model::{Change, Layout, Library, Page, Snapshot, TagName, Timestamp, UiState};

    use super::joining_line;

    #[test]
    fn a_new_tag_other_notes_carry_says_how_many_it_shares() {
        let t = Timestamp::from_millis;
        let mut lib: Library<Vec<Vec<Change>>> = Library::open(
            Snapshot {
                ui: UiState::new(Page::Spaces, None),
                ..Snapshot::default()
            },
            vec![],
            t(0),
        );
        let work = TagName::parse("work").unwrap();
        for at in [1, 2] {
            let note = lib.new_note(Layout::Pages, t(at)).unwrap();
            lib.tag_space(note, &work, t(at)).unwrap();
        }
        assert_eq!(
            joining_line(&lib, "#Work").as_deref(),
            Some("2 notes already have #Work and will be shared when you save.")
        );
        assert_eq!(joining_line(&lib, "ai"), None, "the AI tag itself");
        assert_eq!(joining_line(&lib, "fresh"), None, "no note carries it");
        assert_eq!(joining_line(&lib, "  "), None);
    }
}
