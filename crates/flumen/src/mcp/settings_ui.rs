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

use flumen_model::{AiScope, parse_allowlist_tag};
use gpui::{
    Anchor, AnyElement, App, Context, Entity, Focusable, Role, SharedString, Subscription, Toggled,
    Window, div, prelude::*, px,
};

use super::clients::{ClientKind, ClientStatus, DetectedClient, detect_clients, wanted_way};
use super::settings::{ConnectionSettings, WayIn};
use super::{AskLevel, McpBridge, NotesAccess, mcp_command};
use crate::keys;
use crate::picker::{Dismissed, PickKey, PickRow, Picked, Picker, popup_frame};
use crate::platform::CAPTION_FONT;
use crate::replay::probe;
use crate::settings::{
    button_frame, detail_text, detail_tip, group_heading, group_rule, nested, segment, segments,
    setting_row,
};
use crate::text_field::{Submitted, TextField};
use crate::theme::Theme;

const GLYPH_REFRESH: &str = "\u{E72C}";
/// The project row's choice that takes the project from the folder an app
/// works in.
const FROM_REPO: &str = "From the repo folder name";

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
            _subscriptions: subscriptions,
        }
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
            self.client_notice =
                (!names.is_empty()).then(|| format!("Removed Flumen from {}.", names.join(", ")));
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
            self.tag_error = Some("Enter a tag name of 1 to 40 characters.");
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
                "Find a folder",
                "No shared folder matches.",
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
                        title: FROM_REPO.into(),
                        detail: Some(
                            "A folder in a top-level folder, named like the app's folder".into(),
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
        self.client_notice = Some(format!(
            "Connected {}. {}",
            kind.name(),
            client.restart_hint()
        ));
        cx.notify();
    }

    fn disconnect_one(&mut self, kind: ClientKind, cx: &mut Context<Self>) {
        self.mcp
            .update(cx, |bridge, cx| bridge.disconnect_apps(&[kind], cx));
        self.redetect(cx);
        self.client_error = None;
        self.client_notice = Some(format!("Disconnected {}.", kind.name()));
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
        let chat = match targets.contains(&ClientKind::ClaudeDesktop) {
            true => " Quit the Claude app from the tray and reopen it to use Flumen in Chat.",
            false => "",
        };
        self.client_error = None;
        self.client_notice = (!names.is_empty()).then(|| {
            format!(
                "Connected {}. Restart those apps (or open a new thread) to use Flumen.{chat}",
                names.join(", ")
            )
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

/// A row with its line under the name, dimmed while `dim`.
fn row(
    title: &'static str,
    detail: AnyElement,
    control: impl IntoElement,
    dim: bool,
) -> AnyElement {
    setting_row(title, Some(detail), control)
        .when(dim, |row| row.opacity(0.45))
        .into_any_element()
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
    glyph: &'static str,
    label: &'static str,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let (hover, text) = (theme.hover, theme.text);
    button_frame(
        keys::tab_stop(div().id(id), Role::Button, label, theme),
        false,
        theme,
    )
    .w(px(30.))
    .px_0()
    .font_family(CAPTION_FONT)
    .text_size(px(12.))
    .hover(move |s| s.bg(hover).text_color(text))
    .child(glyph)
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
        1 => Some(format!(
            "1 note already has #{} and will be shared when you save.",
            name.as_str()
        )),
        n => Some(format!(
            "{n} notes already have #{} and will be shared when you save.",
            name.as_str()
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
        let mut group = div()
            .flex()
            .flex_col()
            .child(group_heading("Recent AI changes", theme));
        for (idx, change) in changes.iter().enumerate() {
            let id = change.id;
            let open = self.opened_change == Some(id);
            let when = crate::tabs::history::version_label(change.at, now);
            let asked = match change.confirmed {
                true => ", confirmed in chat",
                false => "",
            };
            let short = format!("{}, {when}{asked}: {}", change.app, change.summary);
            let long = format!(
                "{} {} ({when}{asked}): {}. These notes become the AI apps' instructions and skills. Undo puts the note back as it was just before, as History's restore does.",
                change.app, change.what, change.summary
            );
            let show = row_button(
                ("settings-mcp-change-show", idx),
                if open { "Close" } else { "Show" },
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
                true => row_button(("settings-mcp-change-undo", idx), "Undone", true, theme),
                false => row_button(("settings-mcp-change-undo", idx), "Undo", true, theme)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mcp.update(cx, |bridge, cx| {
                            bridge.undo_changes(vec![id], |_, _| {}, cx)
                        });
                    })),
            };
            let title = match change.undone {
                true => format!("{} (undone)", change.path),
                false => change.path.clone(),
            };
            group = group.child(setting_row(
                div().child(title),
                Some(detail_tip(
                    ("settings-mcp-change-detail", idx),
                    short,
                    long,
                    theme,
                )),
                div().flex().flex_none().gap(px(8.)).child(show).child(undo),
            ));
            if open {
                group = group.child(change_lines(idx, change, theme));
            }
        }
        if total > RECENT_SHOWN {
            let label = match self.all_changes {
                true => "Show fewer",
                false => "Show all",
            };
            let more = row_button("settings-mcp-changes-all", label, true, theme)
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.all_changes = !this.all_changes;
                    cx.notify();
                }));
            group = group.child(setting_row(
                div().child(format!("{} of {total} shown", shown.min(total))),
                None,
                more,
            ));
        }
        if let Some((text, note)) = said {
            group = group.child(message(text, true, theme));
            if let Some(note) = note {
                let history =
                    row_button("settings-mcp-change-history", "Open History", false, theme)
                        .cursor_pointer()
                        .on_click(move |_, window, cx| {
                            window.dispatch_action(Box::new(crate::shell::OpenHistory(note)), cx);
                        });
                group = group.child(div().pt(px(8.)).child(history));
            }
        }
        if let Some(why) = unsaved {
            group = group.child(message(
                format!("Flumen couldn't save this list ({why}); it lasts until Flumen closes."),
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
    let line = |text: String| div().text_size(px(12.)).text_color(theme.muted).child(text);
    let mut col = div().flex().flex_col().gap(px(6.)).pb(px(8.));
    col = col.child(line(format!("{} {}.", change.app, change.what)));
    if !change.lines.is_empty() {
        let rows = change.lines.iter().map(|(side, text)| {
            let (mark, color) = match side {
                super::shared::Side::Same => (" ", theme.faint),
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
                .rounded(px(6.))
                .border_1()
                .border_color(theme.border)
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
        .px(px(8.))
        .py(px(6.))
        .rounded(px(6.))
        .text_size(px(12.))
        .map(|line| match problem {
            true => line.bg(theme.warning).text_color(theme.warning_text),
            false => line.bg(theme.selected).text_color(theme.text),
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
            "Enable Local AI (MCP)",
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
            "Listening on a user-private local pipe. No network ports open."
        } else if enabled {
            "Enabled. Waiting for local pipe server."
        } else {
            "Off by default with zero background threads. Lets local AI apps talk to Flumen."
        };

        // 2. Notes access radio group (Off / Read only / Read & Edit/Create).
        let note_modes = NotesAccess::ALL.into_iter().enumerate().map(|(k, each)| {
            let on = each == settings.notes_access;
            segment(
                keys::disabled(
                    keys::tab_stop(
                        div().id(("settings-mcp-notes", k)),
                        Role::RadioButton,
                        each.label(),
                        &theme,
                    ),
                    !enabled,
                ),
                on,
                enabled,
                &theme,
            )
            .child(probe("settings-mcp-notes", k))
            .child(each.label())
            .when(enabled, |el| {
                el.on_click(cx.listener(move |this, _, _, cx| this.set_notes_access(each, cx)))
            })
        });
        let notes_group =
            segments("settings-mcp-notes", "AI note access", &theme).children(note_modes);

        // 2a. When a change to the notes Connect copies asks first: only
        // with Read & Edit/Create.
        let can_ask = enabled && settings.notes_access.can_write();
        let ask_modes = AskLevel::ALL.into_iter().enumerate().map(|(k, each)| {
            segment(
                keys::disabled(
                    keys::tab_stop(
                        div().id(("settings-mcp-ask", k)),
                        Role::RadioButton,
                        each.label(),
                        &theme,
                    ),
                    !can_ask,
                ),
                each == settings.ask_level,
                can_ask,
                &theme,
            )
            .child(probe("settings-mcp-ask", k))
            .child(each.label())
            .when(can_ask, |el| {
                el.on_click(cx.listener(move |this, _, _, cx| this.set_ask_level(each, cx)))
            })
        });
        let ask_group =
            segments("settings-mcp-ask", "AI changes to shared notes", &theme).children(ask_modes);

        // 2b. Trash switch: only with Read & Edit/Create.
        let can_trash = enabled && settings.notes_access.can_write();
        let trash_on = can_trash && settings.allow_trash;
        let trash_switch = keys::disabled(
            keys::tab_stop(
                div().id("settings-mcp-trash"),
                Role::Switch,
                "Let AI apps move notes to the Trash and back",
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
                    "Save",
                    &theme,
                ),
                !enabled,
            ),
            enabled,
            &theme,
        )
        .child(probe("settings-mcp-tag-apply", 0))
        .child("Save")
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
                .h(px(28.))
                .px(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(theme.border)
                .flex()
                .items_center()
                .text_size(px(13.))
                .text_color(theme.muted)
                .child(tag.clone())
                .into_any_element()
        };
        let tag_control = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .child(div().text_size(px(13.)).text_color(theme.muted).child("#"))
            .child(tag_box)
            .child(apply_btn);

        // 4. Tasks switch.
        let tasks_switch = keys::disabled(
            keys::tab_stop(
                div().id("settings-mcp-tasks"),
                Role::Switch,
                "Allow Tasks access",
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
                "Allow Focus timer access",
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
                row_button("settings-mcp-connect-all", "Connect all", false, &theme)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.connect_all(cx))),
            );
        }
        header_actions = header_actions.child(
            icon_button(
                "settings-mcp-refresh",
                GLYPH_REFRESH,
                "Refresh detected AI apps",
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
                    .child(group_heading("Connected AI apps", &theme))
                    .child(detail_tip(
                        "settings-mcp-apps-detail",
                        "Detected on this PC. One click adds Flumen, other servers untouched.",
                        "Detected on this PC. One click registers Flumen safely without touching other servers.",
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
                WayIn::Command => "Command",
                WayIn::Mcp => "MCP",
            };
            let detail: SharedString = match &client.status {
                ClientStatus::Connected | ClientStatus::NotConnected => {
                    format!("{way_word} · {}", client.detail()).into()
                }
                ClientStatus::NeedsUpdate => {
                    format!("Needs an update · {way_word} · {}", client.detail()).into()
                }
                ClientStatus::ConfigError(msg) => msg.clone().into(),
            };
            let action_el: AnyElement = match &client.status {
                ClientStatus::Connected => {
                    row_button(("settings-mcp-disconnect", idx), "Disconnect", true, &theme)
                        .child(probe("settings-mcp-disconnect", idx))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.disconnect_one(kind, cx);
                        }))
                        .into_any_element()
                }
                ClientStatus::NotConnected => {
                    row_button(("settings-mcp-connect", idx), "Connect", false, &theme)
                        .child(probe("settings-mcp-connect", idx))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.connect_one(kind, cx);
                        }))
                        .into_any_element()
                }
                ClientStatus::NeedsUpdate => {
                    row_button(("settings-mcp-update", idx), "Update", false, &theme)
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
                    .h(px(30.))
                    .px(px(12.))
                    .rounded(px(7.))
                    .bg(theme.warning)
                    .text_size(px(12.5))
                    .text_color(theme.warning_text)
                    .child("Fix config")
                    .into_any_element(),
            };
            // The way-in switch, for an app that can use both.
            let ways = kind.ways();
            let mut way_switch = None;
            if ways.len() > 1 {
                let mut group = segments("settings-mcp-ways", "Way in", &theme);
                for (k, each) in ways.iter().copied().enumerate() {
                    let label = match each {
                        WayIn::Command => "Command",
                        WayIn::Mcp => "MCP",
                    };
                    let live = enabled && (each == WayIn::Mcp || self.command_ready);
                    let option = segment(
                        keys::disabled(
                            keys::tab_stop(
                                div().id(("settings-mcp-way", idx * 2 + k)),
                                Role::RadioButton,
                                label,
                                &theme,
                            ),
                            !live,
                        ),
                        each == way,
                        live,
                        &theme,
                    )
                    .child(label)
                    .when(live && each != way, |el| {
                        el.cursor_pointer().on_click(
                            cx.listener(move |this, _, _, cx| this.set_way(kind, each, cx)),
                        )
                    });
                    group = group.child(option);
                }
                way_switch = Some(group);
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
                            .text_size(px(11.5))
                            .text_color(theme.muted)
                            .child(div().size(px(6.)).rounded(px(999.)).bg(theme.accent))
                            .child("Connected"),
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
                        .text_color(theme.faint)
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
                .unwrap_or_else(|| FROM_REPO.to_owned())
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
                    "Project folder",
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
                    "Project",
                    Some(detail_tip(
                        ("settings-mcp-project-detail", idx),
                        "New notes go here; browse and search start here.",
                        "The folder this app works in. New notes go there, and browse and search start there. From the repo folder name: the shared folder named like the folder the app works in, such as Projects/Flumen for a repo named Flumen.",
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
                "Strict: nothing outside the project",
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
                    "Sees nothing while any app is Strict. Use MCP for it.",
                    "Flumen tells apps apart by a code Connect writes into each app's own config. This app's commands have no place for one, so Flumen can't tell them from another program that names this app. While any app is Strict, a call that can't prove its app sees nothing. Switch this app to MCP to give it its project.",
                    &theme,
                ),
                false if connection.strict && connection.project.is_none() => detail_text(
                    "Sees nothing until you allow the project its first call asks for, or pick one.",
                    &theme,
                )
                .into_any_element(),
                // Set up before connection codes: it proves nothing until
                // Update writes its code.
                false if settings.adopted.contains(kind.key()) => detail_text(
                    "Click Update so its calls carry a code; until then it sees nothing while any app is Strict.",
                    &theme,
                )
                .into_any_element(),
                // Claude Code reads its env when it starts.
                false if way == WayIn::Command && client.files.code_env.is_some() => detail_text(
                    "The app sees nothing outside its project. Restart it after connecting, so its commands carry the code.",
                    &theme,
                )
                .into_any_element(),
                false => detail_text("The app sees nothing outside its project.", &theme)
                    .into_any_element(),
            };
            // A strict app with no project asked for its folder's: it sees
            // nothing until the user allows it here.
            let asked = connection
                .asks
                .clone()
                .filter(|_| connection.strict && connection.project.is_none());
            client_rows.push(nested(
                setting_row("Strict", Some(strict_detail), strict_switch),
                false,
                asked.is_some(),
                &theme,
            ));
            if let Some(asks) = asked {
                let allow = row_button(("settings-mcp-allow", idx), "Allow", false, &theme)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.allow_asked_project(kind, cx);
                    }));
                let other = row_button(("settings-mcp-pick", idx), "Pick another", true, &theme)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_project_picker(kind, window, cx);
                    }));
                client_rows.push(nested(
                    setting_row(
                        div().child(format!("{} asks for {asks}", kind.name())),
                        Some(
                            detail_text(
                                "Its first call worked in a folder named like this project. It sees nothing until you choose.",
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
            .child(group_heading("Connection", &theme))
            .child(row(
                "Enable Local AI (MCP)",
                if enabled {
                    detail_text(master_detail, &theme).into_any_element()
                } else {
                    detail_tip(
                        "settings-mcp-enabled-detail",
                        "Lets local AI apps talk to Flumen. Off by default.",
                        master_detail,
                        &theme,
                    )
                },
                master_switch,
                false,
            ));

        if let Some(err) = error {
            container = container.child(message(err, true, &theme));
        }

        container = container
            .child(group_rule(&theme))
            .child(group_heading("Notes", &theme))
            .child(row(
                "Tagged notes",
                detail_text(
                    format!(
                        "Only notes carrying #{tag} are visible. Permanent delete is never allowed."
                    ),
                    &theme,
                )
                .into_any_element(),
                notes_group,
                !enabled,
            ))
            .child(nested(
                setting_row(
                    "Changes to Preferences and Skills",
                    Some(detail_tip(
                        "settings-mcp-ask-detail",
                        "Every change is told, with Undo. Asking waits for your yes in the app's chat.",
                        "Preferences, Skills, and each project's Index become the AI apps' instructions. Every change an AI app makes to them is told in its reply and here, with Undo. Ask for crucial ones (a rewrite or delete of lines, a Skill, risky text such as a push to main or a secret, a move or Trash) or every change: the app shows you the change in its chat and goes on only on your yes. The app passes that yes on itself, so the notice and Undo stay the check.",
                        &theme,
                    )),
                    ask_group,
                ),
                !can_ask,
                false,
                &theme,
            ))
            .child(nested(
                setting_row(
                    "Move to Trash",
                    Some(detail_tip(
                        "settings-mcp-trash-detail",
                        format!("Move #{tag} notes to the Trash and back. Needs Read & Edit/Create."),
                        format!(
                            "Let AI apps move #{tag} notes to the Trash, see them there, and restore them; you can restore them too. Needs Read & Edit/Create."
                        ),
                        &theme,
                    )),
                    trash_switch,
                ),
                !can_trash,
                false,
                &theme,
            ))
            .child(row(
                "Allowlist tag",
                detail_tip(
                    "settings-mcp-tag-detail",
                    format!("Notes without #{tag} stay hidden, even by ID. Removing it revokes access."),
                    format!(
                        "Notes without #{tag} are completely hidden, even by ID. Removing #{tag} revokes access immediately."
                    ),
                    &theme,
                ),
                tag_control,
                !enabled,
            ));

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
                        format!("{line} Press Enter again to share them, or type another name.")
                    }
                    false => line,
                };
                container = container.child(message(line, asked, &theme));
            }
        }

        container = container
            .child(group_rule(&theme))
            .child(group_heading("Other tools", &theme))
            .child(row(
                "Tasks",
                detail_text(
                    "Allow listing, creating, and updating Flumen tasks.",
                    &theme,
                )
                .into_any_element(),
                tasks_switch,
                !enabled,
            ))
            .child(row(
                "Focus timer",
                detail_text(
                    "Allow reading timer status and starting, pausing, or stopping sessions.",
                    &theme,
                )
                .into_any_element(),
                timer_switch,
                !enabled,
            ))
            .child(group_rule(&theme))
            .child(apps_header);

        if client_rows.is_empty() {
            container = container.child(
                div()
                    .py(px(12.))
                    .text_size(px(12.))
                    .text_color(theme.faint)
                    .child("No supported AI apps detected yet (Claude Code, the Claude app, Codex, Antigravity, Gemini CLI, OpenCode, Pi, Cursor, Windsurf, VS Code Copilot)."),
            );
        } else {
            container = container.child(div().h(px(6.))).children(client_rows);
        }

        if !enabled {
            container = container.child(
                div()
                    .mt(px(10.))
                    .text_size(px(12.))
                    .text_color(theme.faint)
                    .child(
                        "Turn on Enable Local AI (MCP) above so connected apps can reach Flumen.",
                    ),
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

        container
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
