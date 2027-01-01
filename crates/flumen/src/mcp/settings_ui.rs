//! The **AI apps** section of Settings.
//!
//! Off by default. Turning it on, or **Shared notes** on from Off, asks first
//! when notes carry the sharing tag already. Lets the user opt in, share the
//! notes with the sharing tag (default `#ai`) to read, or to read and write
//! (never permanent delete), let AI apps move those notes to the Trash (off by
//! default), say when a change to the apps' own instructions asks first, toggle the
//! Tasks and Focus timer tools, and connect the AI apps found on this PC
//! (Claude Code, the Claude app, Codex, Antigravity, Gemini CLI, OpenCode,
//! Pi, Cursor, Windsurf, VS Code Copilot) with one click. An app that can
//! use both the `flumen` command and MCP picks one in its row's menu.

use crate::i18n::{tr, trc, tx};
use flumen_model::{AiScope, parse_allowlist_tag};
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, MouseButton,
    MouseDownEvent, Pixels, Point, Role, ScrollHandle, SharedString, Subscription, Toggled, Window,
    div, prelude::*, px,
};

use super::clients::{ClientKind, ClientStatus, DetectedClient, detect_clients, wanted_way};
use super::settings::{ConnectionSettings, McpSettings, WayIn};
use super::{AskLevel, McpBridge, NotesAccess, mcp_command, words};
use crate::keys;
use crate::replay::probe;
use crate::settings::{
    bring_into_view, button, button_frame, detail_text, detail_tip, dropdown, group_box,
    group_heading, group_rule, nested, primary_button, question_answers, question_card,
    question_text, setting_row,
};
use crate::spaces::SpacesPage;
use crate::text_field::{Submitted, TextField};
use crate::theme::Theme;

/// A choice the page shows as a dropdown, whose menu is open.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Choice {
    Notes,
    Ask,
    Way(ClientKind),
}

/// What waits for a yes, since it shares notes that carry the sharing tag
/// already.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Asked {
    /// AI apps on.
    TurnOn,
    /// **Shared notes** from Off to this.
    Notes(NotesAccess),
}

impl Asked {
    /// `settings` after the yes.
    fn done(self, settings: &McpSettings) -> McpSettings {
        let mut next = settings.clone();
        match self {
            Asked::TurnOn => next.enabled = true,
            Asked::Notes(access) => next.notes_access = access,
        }
        next
    }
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
    /// The change in Recent AI changes whose lines show.
    opened_change: Option<u64>,
    /// Whether Recent AI changes lists all it keeps, not the newest few.
    all_changes: bool,
    /// The dropdown whose menu is open, and where it opened.
    choice_menu: Option<(Choice, Point<Pixels>)>,
    /// What the AI folder row's **Move** did, for its Undo.
    home_moved: Option<flumen_model::HomeMove>,
    /// The question that shows, if one does.
    asks: Option<Asked>,
    /// Whether the question just opened, so the page scrolls to it.
    brings_question: bool,
    page_scroll: ScrollHandle,
    /// The keys of the main switch and of **Shared notes**: the question
    /// gives them back to the one it came from.
    switch_keys: FocusHandle,
    notes_keys: FocusHandle,
    /// The keys of the question's **Cancel**, which gets them first, so a
    /// stray `Enter` shares nothing.
    cancel_keys: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl LocalAiSettings {
    pub fn new(
        mcp: Entity<McpBridge>,
        page_scroll: ScrollHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> LocalAiSettings {
        let initial_tag = mcp.read(cx).settings().allowlist_tag.clone();
        let tag_field = cx.new(|cx| {
            let mut field = TextField::new("ai", cx).named(tx("Sharing tag")).compact();
            field.set_text(&initial_tag, cx);
            field
        });
        let subscriptions = vec![
            // A publish that finished changes what the apps hold.
            cx.observe(&mcp, |this, _, cx| {
                this.redetect(cx);
                cx.notify();
            }),
            cx.subscribe_in(&tag_field, window, |this, _, _: &Submitted, window, cx| {
                this.apply_tag(window, cx);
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
            opened_change: None,
            all_changes: false,
            choice_menu: None,
            home_moved: None,
            asks: None,
            brings_question: false,
            page_scroll,
            switch_keys: cx.focus_handle().tab_stop(true),
            notes_keys: cx.focus_handle().tab_stop(true),
            cancel_keys: cx.focus_handle().tab_stop(true),
            _subscriptions: subscriptions,
        }
    }

    /// **Move**: AI apps' notes go from the top level into the AI folder.
    fn move_home(&mut self, cx: &mut Context<Self>) {
        let task = McpBridge::move_home(&self.mcp, cx);
        cx.spawn(async move |this, cx| {
            let moved = task.await;
            let _ = this.update(cx, |this, cx| {
                this.home_moved = moved;
                cx.notify();
            });
        })
        .detach();
    }

    /// The AI folder row's **Undo**: puts the notes back where they were.
    fn undo_home_move(&mut self, cx: &mut Context<Self>) {
        if let Some(moved) = self.home_moved.take() {
            McpBridge::undo_home_move(&self.mcp, &moved, cx);
        }
        cx.notify();
    }

    /// The row that moves AI apps' notes from the top level into the AI
    /// folder, while they are there or just moved.
    fn home_row(&self, enabled: bool, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at_top = enabled && self.mcp.read(cx).home_at_top(cx);
        if self.home_moved.is_none() && enabled && self.mcp.read(cx).home_taken(cx) {
            // The person's own private folder named AI: no Move into it.
            return Some(row(
                tr("AI folder"),
                detail_text(
                    tr(
                        "You have a folder named AI that AI apps can’t see. Rename it, or share it with AI apps to keep their notes there.",
                    ),
                    theme,
                )
                .into_any_element(),
                div(),
                false,
            ));
        }
        let (detail, button) = match (&self.home_moved, at_top) {
            (Some(_), _) => (
                tr("Moved your AI notes into the AI folder."),
                row_button("settings-mcp-home-undo", tr("Undo"), false, theme)
                    .child(probe("settings-mcp-home-undo", 0))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.undo_home_move(cx))),
            ),
            (None, true) => (
                tr(
                    "Your AI notes are at the top level of your notes. Move them into the AI folder.",
                ),
                row_button("settings-mcp-home-move", tr("Move"), false, theme)
                    .child(probe("settings-mcp-home-move", 0))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.move_home(cx))),
            ),
            (None, false) => return None,
        };
        Some(row(
            tr("AI folder"),
            detail_text(detail, theme).into_any_element(),
            button,
            false,
        ))
    }

    /// Opens `choice`'s menu at the click, or closes it when it is open.
    fn toggle_choice(&mut self, choice: Choice, event: &ClickEvent, cx: &mut Context<Self>) {
        self.choice_menu = match self.choice_menu {
            Some((open, _)) if open == choice => None,
            _ => Some((choice, event.position())),
        };
        cx.notify();
    }

    /// Opens `choice`'s menu where the right click was.
    fn open_choice_at(&mut self, choice: Choice, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.choice_menu = Some((choice, at));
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
                    MenuRow::new(id, each.label(), move |this: &mut Self, window, cx| {
                        this.pick_notes_access(each, window, cx)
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
                            WayIn::Command => (WAY_ROWS[0], tr("Use the flumen command")),
                            WayIn::Mcp => (WAY_ROWS[1], tr("Use MCP")),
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
        let title = match choice {
            Choice::Notes => tr("Shared notes"),
            Choice::Ask => tr("When AI apps change their own instructions"),
            Choice::Way(_) => tr("How the app reaches Flumen"),
        };
        menu(
            "settings-mcp-choice",
            title,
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

    /// True while the sharing tag text field has focus so `Escape` stays in
    /// the field instead of closing Settings.
    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        self.mcp.read(cx).settings().enabled && self.tag_field.focus_handle(cx).is_focused(window)
    }

    /// The main switch's press. Turning AI apps on asks first when it
    /// shares notes, and a second press takes the question back.
    fn press_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.asks == Some(Asked::TurnOn) {
            self.cancel_question(window, cx);
        } else if self.mcp.read(cx).settings().enabled || !self.ask(Asked::TurnOn, window, cx) {
            self.drop_question(cx);
            self.toggle_enabled(cx);
        }
    }

    /// A pick of **Shared notes**, which asks first when it takes them from
    /// Off and shares notes.
    fn pick_notes_access(
        &mut self,
        access: NotesAccess,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.ask(Asked::Notes(access), window, cx) {
            self.drop_question(cx);
            self.set_notes_access(access, cx);
        }
    }

    /// Asks before `asked` shares notes, with the keys on **Cancel**.
    /// Whether it had to.
    fn ask(&mut self, asked: Asked, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let asks = self.shares_on_yes(asked, cx) > 0;
        if asks {
            self.asks = Some(asked);
            self.brings_question = true;
            window.focus(&self.cancel_keys, cx);
            cx.notify();
        }
        asks
    }

    fn shares_on_yes(&self, asked: Asked, cx: &App) -> usize {
        let bridge = self.mcp.read(cx);
        shares_on_yes(bridge.library().read(cx), bridge.settings(), asked)
    }

    /// The question's yes: does what it asked about.
    fn say_yes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asked = self.asks;
        self.cancel_question(window, cx);
        match asked {
            Some(Asked::TurnOn) if !self.mcp.read(cx).settings().enabled => self.toggle_enabled(cx),
            Some(Asked::Notes(access)) => self.set_notes_access(access, cx),
            _ => {}
        }
    }

    /// Closes the question with nothing changed and the keys back on what
    /// it came from. Whether it was open.
    pub fn cancel_question(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let keys = match self.asks {
            None => return false,
            Some(Asked::TurnOn) => &self.switch_keys,
            Some(Asked::Notes(_)) => &self.notes_keys,
        };
        window.focus(keys, cx);
        self.drop_question(cx);
        true
    }

    /// Closes the question and leaves the keys where they are.
    pub fn drop_question(&mut self, cx: &mut Context<Self>) {
        self.asks = None;
        cx.notify();
    }

    /// The question, while something waits for its answer. It goes when the
    /// last note it asks about is no longer shared.
    fn question(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<(Asked, AnyElement)> {
        let asked = self.asks?;
        let shares = self.shares_on_yes(asked, cx);
        if shares == 0 {
            self.asks = None;
            return None;
        }
        let tag = self.mcp.read(cx).settings().allowlist_tag.clone();
        let (title, text) = SpacesPage::share_question(&tag, shares);
        let opened = std::mem::take(&mut self.brings_question);
        let cancel = button("settings-mcp-on-cancel", tr("Cancel"), theme)
            .track_focus(&self.cancel_keys)
            .on_click(cx.listener(|this, _, window, cx| {
                this.cancel_question(window, cx);
            }));
        let yes = primary_button("settings-mcp-on-yes", tr("Turn on and share"), theme)
            .on_click(cx.listener(|this, _, window, cx| this.say_yes(window, cx)));
        let card = question_card("settings-mcp-on-ask", title.clone(), theme)
            // A screen reader hears how many, and by which tag.
            .aria_label(format!("{title} {text}"))
            .mt(px(10.))
            .child(probe("settings-mcp-on-ask", 0))
            .when(opened, |card| {
                card.child(bring_into_view(&self.page_scroll))
            })
            .child(question_text(text, theme))
            .child(question_answers(cancel, yes));
        Some((asked, card.into_any_element()))
    }

    /// Turning AI apps on lets connected apps reach Flumen and offers to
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

    /// Saves the typed AI tag. While it is refused, or asks for a second
    /// `Enter`, the field keeps the keys.
    fn apply_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.mcp.read(cx).settings().enabled {
            return;
        }
        let raw = self.tag_field.read(cx).text().to_owned();
        let Some(parsed) = parse_allowlist_tag(&raw) else {
            self.tag_error = Some(tr("Enter a tag name of 1 to 40 characters."));
            window.focus(&self.tag_field.focus_handle(cx), cx);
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
            window.focus(&self.tag_field.focus_handle(cx), cx);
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
        let connected = self
            .mcp
            .read(cx)
            .settings()
            .connected
            .contains_key(kind.key());
        // Said before anything is saved, or Settings would show a way in
        // that the app's files don't have.
        if connected && let Some(why) = super::connect::wont_stay() {
            return self.say_not_connected(why, cx);
        }
        self.edit_connection(
            kind,
            |c| c.way = (way != kind.default_way()).then_some(way),
            cx,
        );
        if connected {
            let done = self
                .mcp
                .update(cx, |bridge, cx| bridge.connect_app(kind, way, cx));
            if let Err(why) = done {
                self.client_error = Some(why);
            }
        }
        self.redetect(cx);
        cx.notify();
    }

    fn connect_one(&mut self, kind: ClientKind, cx: &mut Context<Self>) {
        let Some(client) = self.clients.iter().find(|c| c.kind == kind).cloned() else {
            return;
        };
        let way = self.way_for(kind, cx);
        let done = self
            .mcp
            .update(cx, |bridge, cx| bridge.connect_app(kind, way, cx));
        if let Err(why) = done {
            return self.say_not_connected(why, cx);
        }
        self.client_error = None;
        self.client_notice = Some(trf!(
            "Connected {app}. {restart}",
            app = kind.name(),
            restart = client.restart_hint()
        ));
        cx.notify();
    }

    fn say_not_connected(&mut self, why: String, cx: &mut Context<Self>) {
        self.client_notice = None;
        self.client_error = Some(why);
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
            let done = self
                .mcp
                .update(cx, |bridge, cx| bridge.connect_app(*kind, way, cx));
            if let Err(why) = done {
                return self.say_not_connected(why, cx);
            }
        }
        let names: Vec<&str> = targets.iter().map(|k| k.name()).collect();
        let chat = targets.contains(&ClientKind::ClaudeDesktop);
        self.client_error = None;
        self.client_notice = (!names.is_empty()).then(|| {
            let apps = names.join(trc("list separator", ", "));
            match chat {
                true => words::connected_with_claude(&apps),
                false => trf!(
                    "Connected {apps}. Restart those apps (or open a new thread) to use Flumen.",
                    apps = apps
                ),
            }
        });
        cx.notify();
    }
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
    if muted {
        return muted_button(id, label, theme.text, theme);
    }
    button_frame(
        keys::tab_stop(div().id(id), Role::Button, label, theme),
        true,
        theme,
    )
    .min_w(px(88.))
    .child(label)
}

/// A `row_button` that is faded and still works. Its words are `lit` under
/// the pointer.
fn muted_button(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    lit: gpui::Hsla,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.hover;
    crate::ui::button_rest(
        keys::tab_stop(div().id(id), Role::Button, label, theme),
        crate::ui::Kind::Default,
        crate::ui::Size::Small,
        theme,
    )
    .opacity(0.45)
    .min_w(px(88.))
    .hover(move |s| s.bg(hover).text_color(lit))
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

/// How many notes AI apps see as soon as they are on: the ones that carry
/// the sharing tag, which every note in a shared folder does unless it was
/// taken off. The ones in the Trash count where AI apps may use the Trash.
fn shares_when_on<P: flumen_model::Persist>(
    library: &flumen_model::Library<P>,
    settings: &McpSettings,
) -> usize {
    if !settings.notes_access.can_read() {
        return 0;
    }
    let scope = AiScope::new(settings.allowlist_tag.clone());
    let trashed = match settings.can_trash() {
        true => library.ai_trashed_notes(&scope).len(),
        false => 0,
    };
    library.ai_visible_notes(&scope).len() + trashed
}

/// How many notes a yes to `asked` lets AI apps see: none when they see the
/// shared notes now, or still see none after it.
fn shares_on_yes<P: flumen_model::Persist>(
    library: &flumen_model::Library<P>,
    settings: &McpSettings,
    asked: Asked,
) -> usize {
    let next = asked.done(settings);
    match (
        settings.enabled && settings.notes_access.can_read(),
        next.enabled,
    ) {
        (false, true) => shares_when_on(library, &next),
        _ => 0,
    }
}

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
            let long = match change.folder {
                Some(_) => trf!(
                    "{app} {what} ({when}). Undo puts the folder back where it was, with its name.",
                    app = change.app,
                    what = change.what,
                    when = when
                ),
                None => trf!(
                    "{app} {what} ({when}): {summary}. These notes become the AI apps’ instructions and skills. Undo puts the note back as it was just before, as History’s restore does.",
                    app = change.app,
                    what = change.what,
                    when = when,
                    summary = change.summary
                ),
            };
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
                    div().child(title.clone()),
                    Some(detail_tip(
                        ("settings-mcp-change-detail", idx),
                        short,
                        long.clone(),
                        theme,
                    )),
                    div().flex().flex_none().gap(px(8.)).child(show).child(undo),
                )
                .id(("settings-mcp-change", idx))
                // Which change its Show and Undo are for.
                .role(Role::Group)
                .aria_label(title)
                .aria_description(long)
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
        Some(group.into_any_element())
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

/// A line about what just happened, which a screen reader hears too.
fn message(text: impl Into<SharedString>, problem: bool, theme: &Theme) -> AnyElement {
    let text = text.into();
    crate::ui::says(div().id(text.clone()), text.clone())
        .mt(px(10.))
        .px(px(10.))
        .py(px(7.))
        .rounded(px(crate::ui::R2))
        .text_size(px(crate::ui::TEXT_SM))
        .map(|line| match problem {
            true => line.bg(theme.warning).text_color(theme.warning_text),
            false => line.bg(theme.accent_soft).text_color(theme.ink),
        })
        .child(text)
        .into_any_element()
}

impl Render for LocalAiSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let (settings, error) = {
            let bridge = self.mcp.read(cx);
            (bridge.settings().clone(), bridge.last_error())
        };
        let enabled = settings.enabled;
        let tag = settings.allowlist_tag.clone();

        // 1. Master switch.
        let master_switch = keys::tab_stop(
            div().id("settings-mcp-enabled"),
            Role::Switch,
            tr("Let AI apps use Flumen"),
            &theme,
        )
        .aria_toggled(if enabled {
            Toggled::True
        } else {
            Toggled::False
        })
        .track_focus(&self.switch_keys)
        .relative()
        .flex_none()
        .child(probe("settings-mcp-enabled", 0))
        .child(crate::focus_page::switch(enabled, &theme))
        .cursor_pointer()
        .on_click(cx.listener(|this, _, window, cx| this.press_switch(window, cx)));

        let master_detail = match enabled {
            true => tr(words::REACHABLE),
            false => tr(
                "Apps such as Claude Code or Cursor can read and write the notes you share. Off until you turn it on.",
            ),
        };

        // 2. Shared notes as a dropdown (Off / Read / Read and write).
        let notes_open = matches!(self.choice_menu, Some((Choice::Notes, _)));
        let notes_group = dropdown(
            keys::disabled(
                keys::tab_stop(
                    div().id("settings-mcp-notes"),
                    Role::Button,
                    trf!(
                        "Shared notes, {access}",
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
        .track_focus(&self.notes_keys)
        .child(probe("settings-mcp-notes", 0))
        .when(enabled, |el| {
            el.on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                this.toggle_choice(Choice::Notes, event, cx)
            }))
        });

        // 2a. When a change to the notes Connect copies asks first: only
        // with Read and write.
        let can_ask = enabled && settings.notes_access.can_write();
        let ask_open = matches!(self.choice_menu, Some((Choice::Ask, _)));
        let ask_group = dropdown(
            keys::disabled(
                keys::tab_stop(
                    div().id("settings-mcp-ask"),
                    Role::Button,
                    trf!(
                        "When AI apps change their own instructions, {level}",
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

        // 2b. Trash switch: only with Read and write.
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

        // 3. Sharing tag field + Save button.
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
            el.on_click(cx.listener(|this, _, window, cx| this.apply_tag(window, cx)))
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

        // 6. Apps, a group whose heading carries its actions.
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
                tr("Look for AI apps again"),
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
                    .child(group_heading(tr("Apps"), &theme))
                    .child(detail_text(tr(words::APPS_FOUND), &theme)),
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
            // An app that can use both ways says when it uses the command.
            let both = kind.ways().len() > 1;
            let short: SharedString = match &client.status {
                ClientStatus::ConfigError(msg) => msg.clone().into(),
                status => {
                    let mut line = client.detail();
                    if matches!(status, ClientStatus::NeedsUpdate) {
                        line = trf!("Needs an update. {detail}", detail = line);
                    } else {
                        // The list starts the line here, in any language.
                        line = super::clients::line_start(&line, crate::i18n::current());
                    }
                    // How a connected app reaches Flumen, in plain words.
                    if set_up {
                        line = match way {
                            WayIn::Command => {
                                trf!("{detail}. Uses the flumen command.", detail = line)
                            }
                            WayIn::Mcp => trf!("{detail}. Uses MCP.", detail = line),
                        };
                    }
                    line.into()
                }
            };
            let long: SharedString = match &client.status {
                ClientStatus::ConfigError(msg) => trf!(
                    "{error} Fix the file, then look for apps again.",
                    error = msg
                )
                .into(),
                // The row's line leads only when it ends as a sentence, which
                // it does once the app is set up ("... Uses MCP."). Before
                // that it is a bare list of places, which the row shows
                // whole, so the tooltip leaves it out.
                _ => trf!(
                    "{detail} Connect writes to {files}.",
                    detail = if set_up {
                        short.to_string()
                    } else {
                        String::new()
                    },
                    files = client.files_for(way)
                )
                .trim_start()
                .to_owned()
                .into(),
            };
            let action_el: AnyElement = match &client.status {
                ClientStatus::Connected => muted_button(
                    ("settings-mcp-disconnect", idx),
                    tr("Disconnect"),
                    theme.danger,
                    &theme,
                )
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
                    .child(tr("Can’t connect"))
                    .into_any_element(),
            };
            // The way in, for an app that can use both: a small menu.
            let mut way_button = None;
            if both {
                let open = matches!(self.choice_menu, Some((Choice::Way(k), _)) if k == kind);
                way_button = Some(
                    keys::disabled(
                        crate::ui::icon_button(
                            ("settings-mcp-way", idx),
                            crate::editor::icons::MORE,
                            tr("How the app reaches Flumen"),
                            crate::ui::H,
                            crate::ui::Lit::Off,
                            &theme,
                        ),
                        !enabled,
                    )
                    .aria_expanded(open)
                    .child(probe("settings-mcp-way", idx))
                    .when(!enabled, |el| el.opacity(0.42))
                    // No tooltip over the menu it opened.
                    .when(enabled && !open, |el| {
                        el.tooltip(crate::key_sheet::tooltip(
                            tr("How the app reaches Flumen"),
                            &[],
                        ))
                    })
                    .when(enabled, |el| {
                        el.cursor_pointer().on_click(cx.listener(
                            move |this, event: &ClickEvent, _, cx| {
                                this.toggle_choice(Choice::Way(kind), event, cx)
                            },
                        ))
                    }),
                );
            }
            let controls = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .child(action_el)
                .children(way_button);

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
            let lines = detail_tip(("settings-mcp-app-detail", idx), short, long, &theme);
            let lines = match problem {
                true => div()
                    .text_color(theme.warning_text)
                    .child(lines)
                    .into_any_element(),
                false => lines,
            };
            client_rows.push(
                setting_row(title_line, Some(lines), controls)
                    .id(("settings-mcp-app", idx))
                    // Which app its buttons are for.
                    .role(Role::Group)
                    .aria_label(kind.name())
                    .when(both && enabled, |row| {
                        row.on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                this.open_choice_at(Choice::Way(kind), event.position, cx)
                            }),
                        )
                    })
                    .into_any_element(),
            );
        }

        let mut container = div()
            .id("settings-local-ai")
            .flex()
            .flex_col()
            .w_full()
            // As far under the page's name as a group's heading.
            .pt(px(24.))
            .child(group_box(
                [row(
                    tr("Let AI apps use Flumen"),
                    detail_text(master_detail, &theme).into_any_element(),
                    master_switch,
                    false,
                )],
                &theme,
            ));

        // The question shows under what it came from.
        let (ask_on, ask_notes) = match self.question(&theme, cx) {
            Some((Asked::TurnOn, card)) => (Some(card), None),
            Some((Asked::Notes(_), card)) => (None, Some(card)),
            None => (None, None),
        };
        container = container.children(ask_on);

        if let Some(err) = error {
            container = container.child(message(err, true, &theme));
        }

        let home_row = self.home_row(enabled, &theme, cx);
        container = container
            .child(group_rule(&theme))
            .child(group_heading(tr("Notes"), &theme));
        let to_shared_notes = home_row.iter().len() + 1;
        let mut notes_rows: Vec<AnyElement> = home_row.into_iter().chain([row(
                tr("Shared notes"),
                detail_text(
                    trf!(
                        "The AI folder, folders you share, and notes with #{tag}.",
                        tag = tag
                    ),
                    &theme,
                )
                .into_any_element(),
                // A dropdown mutes its own words while disabled.
                notes_group,
                false,
            ),
                setting_row(
                    tr("When AI apps change their own instructions"),
                    Some(detail_tip(
                        "settings-mcp-ask-detail",
                        tr("Preferences, Skills and each project’s Index."),
                        tr("These notes become the AI apps’ instructions. Each change shows below, with Undo. To ask, the app shows you the change in its chat and goes on only when you say yes."),
                        &theme,
                    )),
                    ask_group,
                ).into_any_element(),
                setting_row(
                    tr("Move notes to the Trash"),
                    Some(detail_text(
                        tr("AI apps can move shared notes to the Trash and back, never delete them for good. Needs Read and write."),
                        &theme,
                    ).into_any_element()),
                    faded(trash_switch, !can_trash),
                ).into_any_element(),
            row(
                tr("Sharing tag"),
                detail_text(
                    trf!("A note with #{tag} is shared wherever it is.", tag = tag),
                    &theme,
                )
                .into_any_element(),
                tag_control,
                !enabled,
            )]).collect();
        // The question parts the box right under Shared notes.
        container = match ask_notes {
            None => container.child(group_box(notes_rows, &theme)),
            Some(card) => {
                let rest = notes_rows.split_off(to_shared_notes);
                container
                    .child(group_box(notes_rows, &theme))
                    .child(card)
                    .child(group_box(rest, &theme).mt(px(10.)))
            }
        };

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
                    .child(tr(words::NO_APPS)),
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
                        "Turn on Let AI apps use Flumen above so connected apps can reach Flumen.",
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

        if let Some(changes) = self.recent_changes(&theme, cx) {
            container = container.child(group_rule(&theme)).child(changes);
        }

        let menu = self
            .choice_menu
            .map(|(choice, at)| self.choice_menu_element(choice, at, cx));
        container.children(menu)
    }
}

#[cfg(test)]
mod sharing_tests {
    use flumen_model::{
        Change, Layout, Library, Page, Snapshot, SpaceId, TagId, TagName, Timestamp, UiState,
    };

    use super::{Asked, McpSettings, NotesAccess, joining_line, shares_on_yes, shares_when_on};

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

    fn note(lib: &mut Lib) -> SpaceId {
        lib.new_note(Layout::Pages, t(1)).unwrap()
    }

    fn tag(lib: &mut Lib, note: SpaceId, name: &str) -> TagId {
        lib.tag_space(note, &TagName::parse(name).unwrap(), t(2))
            .unwrap()
    }

    #[test]
    fn turning_ai_apps_on_counts_the_notes_it_shares() {
        let settings = McpSettings::default();
        let mut lib = open();
        note(&mut lib);
        let other = note(&mut lib);
        tag(&mut lib, other, "work");
        assert_eq!(shares_when_on(&lib, &settings), 0, "no note is shared yet");

        let by_hand = note(&mut lib);
        let ai = tag(&mut lib, by_hand, "ai");
        assert_eq!(shares_when_on(&lib, &settings), 1, "a note with the tag");

        let folder = lib.create_folder("Projects", None, t(3)).unwrap();
        let inside = lib.create_folder("Plans", Some(folder), t(3)).unwrap();
        for at in [folder, folder, inside] {
            let id = note(&mut lib);
            lib.set_space_folder(id, Some(at)).unwrap();
        }
        assert_eq!(shares_when_on(&lib, &settings), 1, "a private folder");
        lib.set_folder_shared(folder, true, t(4)).unwrap();
        assert_eq!(
            shares_when_on(&lib, &settings),
            4,
            "the notes of a shared folder and of the folder inside it"
        );

        let hidden = note(&mut lib);
        lib.set_space_folder(hidden, Some(folder)).unwrap();
        assert_eq!(shares_when_on(&lib, &settings), 5);
        lib.untag_space(hidden, ai).unwrap();
        assert_eq!(
            shares_when_on(&lib, &settings),
            4,
            "a note hidden in a shared folder stays hidden"
        );
    }

    #[test]
    fn turning_ai_apps_on_counts_by_the_tag_in_settings() {
        let mut lib = open();
        for _ in 0..2 {
            let id = note(&mut lib);
            tag(&mut lib, id, "Helpers");
        }
        let one = note(&mut lib);
        tag(&mut lib, one, "ai");
        let settings = McpSettings {
            allowlist_tag: "helpers".to_owned(),
            ..McpSettings::default()
        };
        assert_eq!(shares_when_on(&lib, &settings), 2);
    }

    #[test]
    fn turning_ai_apps_on_shares_nothing_while_shared_notes_is_off() {
        let mut lib = open();
        let id = note(&mut lib);
        tag(&mut lib, id, "ai");
        for (notes_access, shares) in [
            (NotesAccess::Off, 0),
            (NotesAccess::ReadOnly, 1),
            (NotesAccess::ReadWrite, 1),
        ] {
            let settings = McpSettings {
                notes_access,
                ..McpSettings::default()
            };
            assert_eq!(shares_when_on(&lib, &settings), shares, "{notes_access:?}");
        }
    }

    #[test]
    fn shared_notes_ask_only_from_off_and_while_ai_apps_are_on() {
        use NotesAccess::{Off, ReadOnly, ReadWrite};
        let mut lib = open();
        let settings = |enabled, notes_access| McpSettings {
            enabled,
            notes_access,
            ..McpSettings::default()
        };
        let asks = |lib: &Lib, enabled, from, to| {
            shares_on_yes(lib, &settings(enabled, from), Asked::Notes(to))
        };
        note(&mut lib);
        assert_eq!(asks(&lib, true, Off, ReadOnly), 0, "no note is shared yet");
        for _ in 0..2 {
            let id = note(&mut lib);
            tag(&mut lib, id, "ai");
        }
        for from in NotesAccess::ALL {
            for to in NotesAccess::ALL {
                let shares = match (from, to) {
                    (Off, ReadOnly | ReadWrite) => 2,
                    _ => 0,
                };
                assert_eq!(asks(&lib, true, from, to), shares, "{from:?} to {to:?}");
                // AI apps see nothing yet; turning them on asks then.
                assert_eq!(asks(&lib, false, from, to), 0, "off, {from:?} to {to:?}");
            }
        }
    }

    #[test]
    fn shared_notes_to_read_and_write_count_the_trash_ai_apps_may_use() {
        let mut lib = open();
        for trashed in [false, true] {
            let id = note(&mut lib);
            tag(&mut lib, id, "ai");
            if trashed {
                lib.trash_space(id, t(5));
            }
        }
        let settings = McpSettings {
            enabled: true,
            notes_access: NotesAccess::Off,
            allow_trash: true,
            ..McpSettings::default()
        };
        for (to, shares) in [(NotesAccess::ReadOnly, 1), (NotesAccess::ReadWrite, 2)] {
            assert_eq!(
                shares_on_yes(&lib, &settings, Asked::Notes(to)),
                shares,
                "{to:?}"
            );
        }
    }

    #[test]
    fn turning_ai_apps_on_asks_only_while_they_are_off() {
        let mut lib = open();
        let id = note(&mut lib);
        tag(&mut lib, id, "ai");
        for (enabled, notes_access, shares) in [
            (false, NotesAccess::ReadOnly, 1),
            (false, NotesAccess::Off, 0),
            (true, NotesAccess::ReadOnly, 0),
        ] {
            let settings = McpSettings {
                enabled,
                notes_access,
                ..McpSettings::default()
            };
            assert_eq!(
                shares_on_yes(&lib, &settings, Asked::TurnOn),
                shares,
                "{enabled} {notes_access:?}"
            );
        }
    }

    #[test]
    fn a_shared_note_in_the_trash_counts_only_where_ai_apps_use_the_trash() {
        let mut lib = open();
        let id = note(&mut lib);
        tag(&mut lib, id, "ai");
        lib.trash_space(id, t(5));
        for (notes_access, allow_trash, shares) in [
            (NotesAccess::ReadOnly, false, 0),
            (NotesAccess::ReadWrite, false, 0),
            // The switch does nothing without Read and write.
            (NotesAccess::ReadOnly, true, 0),
            (NotesAccess::ReadWrite, true, 1),
        ] {
            let settings = McpSettings {
                notes_access,
                allow_trash,
                ..McpSettings::default()
            };
            assert_eq!(
                shares_when_on(&lib, &settings),
                shares,
                "{notes_access:?}, Trash {allow_trash}"
            );
        }
    }

    #[test]
    fn a_new_tag_other_notes_carry_says_how_many_it_shares() {
        let mut lib = open();
        for _ in 0..2 {
            let id = note(&mut lib);
            tag(&mut lib, id, "work");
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
