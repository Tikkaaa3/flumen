//! The **Local AI (MCP)** section of Settings.
//!
//! Off by default. Lets the user opt in, pick read-only vs read+edit/create
//! access for allowlist-tagged notes (never permanent delete), let AI apps
//! move those notes to the Trash (off by default), customize the
//! allowlist tag (default `#ai`), toggle Tasks and Focus timer tools, and
//! connect detected local AI harnesses (Claude Code, Codex, Antigravity,
//! OpenCode, Pi, Claude Desktop, Cursor, Windsurf) with one click.

use focus_model::parse_allowlist_tag;
use gpui::{
    AnyElement, App, Context, Entity, Focusable, Role, SharedString, Subscription, Toggled, Window,
    div, prelude::*, px,
};

use super::clients::{
    ClientKind, ClientStatus, DetectedClient, Surface, connect_client, detect_clients,
    disconnect_client,
};
use super::{McpBridge, NotesAccess, mcp_command};
use crate::focus_page::secondary;
use crate::keys;
use crate::platform::CAPTION_FONT;
use crate::replay::probe;
use crate::text_field::{Submitted, TextField};
use crate::theme::Theme;

const GLYPH_REFRESH: &str = "\u{E72C}";

pub struct LocalAiSettings {
    mcp: Entity<McpBridge>,
    tag_field: Entity<TextField>,
    tag_error: Option<&'static str>,
    clients: Vec<DetectedClient>,
    client_notice: Option<String>,
    client_error: Option<String>,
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
            cx.observe(&mcp, |_, _, cx| cx.notify()),
            cx.subscribe_in(&tag_field, window, |this, _, _: &Submitted, _, cx| {
                this.apply_tag(cx);
            }),
        ];
        let clients = detect_clients(&mcp_command());
        LocalAiSettings {
            mcp,
            tag_field,
            tag_error: None,
            clients,
            client_notice: None,
            client_error: None,
            _subscriptions: subscriptions,
        }
    }

    /// True while the allowlist tag text field has focus so `Escape` stays in
    /// the field instead of closing Settings.
    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        self.mcp.read(cx).settings().enabled && self.tag_field.focus_handle(cx).is_focused(window)
    }

    /// Turning Local AI on lets connected apps reach Focus and offers to
    /// connect the ones found. Turning it off also takes Focus out of every
    /// app's config, so nothing is left registered while it is off.
    fn toggle_enabled(&mut self, cx: &mut Context<Self>) {
        let turning_off = self.mcp.read(cx).settings().enabled;
        self.mcp.update(cx, |bridge, cx| {
            let mut next = bridge.settings().clone();
            next.enabled = !next.enabled;
            bridge.update_settings(next, cx);
        });
        let command = mcp_command();
        self.clients = detect_clients(&command);
        if !turning_off {
            self.client_notice = None;
            self.client_error = None;
            cx.notify();
            return;
        }
        let registered: Vec<DetectedClient> = self
            .clients
            .iter()
            .filter(|c| {
                matches!(
                    c.status,
                    ClientStatus::Connected | ClientStatus::NeedsUpdate
                )
            })
            .cloned()
            .collect();
        let mut removed = Vec::new();
        let mut errors = Vec::new();
        for client in registered {
            match disconnect_client(&client) {
                Ok(()) => removed.push(client.kind.name()),
                Err(err) => errors.push(format!("{}: {err}", client.kind.name())),
            }
        }
        self.clients = detect_clients(&command);
        self.client_notice =
            (!removed.is_empty()).then(|| format!("Removed Focus from {}.", removed.join(", ")));
        self.client_error = (!errors.is_empty()).then(|| errors.join(" · "));
        cx.notify();
    }

    fn set_notes_access(&mut self, access: NotesAccess, cx: &mut Context<Self>) {
        self.mcp.update(cx, |bridge, cx| {
            let mut next = bridge.settings().clone();
            next.notes_access = access;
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
        self.tag_field.update(cx, |f, cx| f.set_text(&clean, cx));
        self.mcp.update(cx, |bridge, cx| {
            let mut next = bridge.settings().clone();
            next.allowlist_tag = clean;
            bridge.update_settings(next, cx);
        });
    }

    fn refresh_clients(&mut self, cx: &mut Context<Self>) {
        self.clients = detect_clients(&mcp_command());
        self.client_notice = None;
        self.client_error = None;
        cx.notify();
    }

    fn connect_one(&mut self, kind: ClientKind, cx: &mut Context<Self>) {
        let mcp_exe = mcp_command();
        let Some(client) = self.clients.iter().find(|c| c.kind == kind).cloned() else {
            return;
        };
        match connect_client(&client, &mcp_exe) {
            Ok(()) => {
                self.clients = detect_clients(&mcp_exe);
                self.client_error = None;
                self.client_notice = Some(format!(
                    "Connected {}. {}",
                    kind.name(),
                    client.restart_hint()
                ));
            }
            Err(err) => {
                self.client_notice = None;
                self.client_error = Some(format!("{}: {err}", kind.name()));
            }
        }
        cx.notify();
    }

    fn disconnect_one(&mut self, kind: ClientKind, cx: &mut Context<Self>) {
        let mcp_exe = mcp_command();
        let Some(client) = self.clients.iter().find(|c| c.kind == kind).cloned() else {
            return;
        };
        match disconnect_client(&client) {
            Ok(()) => {
                self.clients = detect_clients(&mcp_exe);
                self.client_error = None;
                self.client_notice = Some(format!("Disconnected {}.", kind.name()));
            }
            Err(err) => {
                self.client_notice = None;
                self.client_error = Some(format!("{}: {err}", kind.name()));
            }
        }
        cx.notify();
    }

    fn connect_all(&mut self, cx: &mut Context<Self>) {
        let mcp_exe = mcp_command();
        let targets: Vec<DetectedClient> = self
            .clients
            .iter()
            .filter(|c| {
                matches!(
                    c.status,
                    ClientStatus::NotConnected | ClientStatus::NeedsUpdate
                )
            })
            .cloned()
            .collect();
        let mut connected = Vec::new();
        let mut errors = Vec::new();
        let mut chat = false;
        for client in targets {
            match connect_client(&client, &mcp_exe) {
                Ok(()) => {
                    connected.push(client.kind.name());
                    chat |= client.kind == ClientKind::Claude
                        && client.surfaces.contains(&Surface::Desktop);
                }
                Err(err) => errors.push(format!("{}: {err}", client.kind.name())),
            }
        }
        self.clients = detect_clients(&mcp_exe);
        self.client_notice = if connected.is_empty() {
            None
        } else {
            let desktop = match chat {
                true => " Quit Claude Desktop from the tray and reopen it to use Focus in Chat.",
                false => "",
            };
            Some(format!(
                "Connected {}. Restart those apps (or open a new thread) to use Focus tools.{desktop}",
                connected.join(", ")
            ))
        };
        self.client_error = if errors.is_empty() {
            None
        } else {
            Some(errors.join(" · "))
        };
        cx.notify();
    }
}

fn row(
    title: &'static str,
    detail: impl Into<SharedString>,
    control: impl IntoElement,
    theme: &Theme,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(16.))
        .min_h(px(64.))
        .py(px(8.))
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(14.)).child(title))
                .child(
                    div()
                        .mt(px(2.))
                        .text_size(px(12.5))
                        .text_color(theme.faint)
                        .child(detail.into()),
                ),
        )
        .child(control)
        .into_any_element()
}

/// Calm neutral button matching Focus's native Settings controls.
fn row_button(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    muted: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.hover;
    let text = theme.text;
    keys::tab_stop(div().id(id), Role::Button, label, theme)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .min_w(px(88.))
        .h(px(28.))
        .px(px(12.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .text_size(px(12.))
        .text_color(if muted { theme.muted } else { theme.text })
        .hover(move |s| s.bg(hover).text_color(text))
        .child(label)
}

fn icon_button(
    id: &'static str,
    glyph: &'static str,
    label: &'static str,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.hover;
    let text = theme.text;
    keys::tab_stop(div().id(id), Role::Button, label, theme)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(28.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .font_family(CAPTION_FONT)
        .text_size(px(12.))
        .text_color(theme.muted)
        .hover(move |s| s.bg(hover).text_color(text))
        .child(glyph)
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
        let hover = theme.hover;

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
            "Off by default with zero background threads. Lets local AI apps talk to Focus."
        };

        // 2. Notes access radio group (Off / Read only / Read & Edit/Create).
        let note_modes = NotesAccess::ALL.into_iter().enumerate().map(|(k, each)| {
            let on = each == settings.notes_access;
            keys::disabled(
                keys::tab_stop(
                    div().id(("settings-mcp-notes", k)),
                    Role::RadioButton,
                    each.label(),
                    &theme,
                ),
                !enabled,
            )
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .relative()
            .flex()
            .items_center()
            .h(px(26.))
            .px(px(10.))
            .rounded(px(6.))
            .text_size(px(12.))
            .when(on && enabled, |el| el.bg(theme.selected))
            .when(!on || !enabled, |el| el.text_color(theme.muted))
            .when(enabled && !on, |el| el.hover(move |s| s.bg(hover)))
            .child(probe("settings-mcp-notes", k))
            .child(each.label())
            .when(enabled, |el| {
                el.on_click(cx.listener(move |this, _, _, cx| this.set_notes_access(each, cx)))
            })
        });
        let notes_group = div()
            .id("settings-mcp-notes")
            .role(Role::RadioGroup)
            .aria_label("AI note access")
            .flex()
            .flex_none()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(9.))
            .border_1()
            .border_color(theme.border)
            .when(!enabled, |el| el.opacity(0.5))
            .children(note_modes);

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
        .when(!can_trash, |el| el.opacity(0.45))
        .child(probe("settings-mcp-trash", 0))
        .child(crate::focus_page::switch(trash_on, &theme))
        .when(can_trash, |el| {
            el.on_click(cx.listener(|this, _, _, cx| this.toggle_trash(cx)))
        });

        // 3. Allowlist tag field + Save button.
        let apply_btn = keys::disabled(
            secondary("settings-mcp-tag-apply", "Save", &theme),
            !enabled,
        )
        .flex_none()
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
            .when(!enabled, |el| el.opacity(0.5))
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
        .when(!enabled, |el| el.opacity(0.45))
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
        .when(!enabled, |el| el.opacity(0.45))
        .child(probe("settings-mcp-timer", 0))
        .child(crate::focus_page::switch(
            enabled && settings.allow_timer,
            &theme,
        ))
        .when(enabled, |el| {
            el.on_click(cx.listener(|this, _, _, cx| this.toggle_timer(cx)))
        });

        // 6. Connected AI apps — flat native section matching Settings rows.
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
            .mt(px(22.))
            .pb(px(12.))
            .border_b_1()
            .border_color(theme.border)
            .flex()
            .items_center()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Connected AI apps"),
                    )
                    .child(
                        div()
                            .mt(px(2.))
                            .text_size(px(12.5))
                            .text_color(theme.faint)
                            .child("Detected on this PC. One click registers Focus safely without touching other servers."),
                    ),
            )
            .child(header_actions);

        let client_rows: Vec<AnyElement> = self
            .clients
            .iter()
            .enumerate()
            .map(|(idx, client)| {
                let kind = client.kind;
                let connected = matches!(client.status, ClientStatus::Connected);
                let problem = matches!(client.status, ClientStatus::ConfigError(_));
                let detail: SharedString = match &client.status {
                    ClientStatus::Connected => client.detail().into(),
                    ClientStatus::NotConnected => client.detail().into(),
                    ClientStatus::NeedsUpdate => {
                        format!("Outdated path · {}", client.detail()).into()
                    }
                    ClientStatus::ConfigError(msg) => msg.clone().into(),
                };
                let action_el: AnyElement = match &client.status {
                    ClientStatus::Connected => {
                        row_button(("settings-mcp-disconnect", idx), "Disconnect", true, &theme)
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.disconnect_one(kind, cx);
                            }))
                            .into_any_element()
                    }
                    ClientStatus::NotConnected => {
                        row_button(("settings-mcp-connect", idx), "Connect", false, &theme)
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.connect_one(kind, cx);
                            }))
                            .into_any_element()
                    }
                    ClientStatus::NeedsUpdate => {
                        row_button(("settings-mcp-update", idx), "Update", false, &theme)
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
                        .h(px(28.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .bg(theme.warning)
                        .text_size(px(12.))
                        .text_color(theme.warning_text)
                        .child("Fix config")
                        .into_any_element(),
                };

                let mut title_line = div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_size(px(13.5)).child(kind.name()));
                if connected {
                    title_line = title_line.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_size(px(11.5))
                            .text_color(theme.muted)
                            .child(div().size(px(6.)).rounded(px(999.)).bg(theme.accent))
                            .child("Connected"),
                    );
                }

                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .min_h(px(56.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(title_line)
                            .child(
                                div()
                                    .mt(px(2.))
                                    .text_size(px(12.))
                                    .truncate()
                                    .text_color(if problem {
                                        theme.warning_text
                                    } else {
                                        theme.faint
                                    })
                                    .child(detail),
                            )
                            .child(
                                div()
                                    .mt(px(1.))
                                    .text_size(px(11.))
                                    .truncate()
                                    .text_color(theme.faint)
                                    .child(client.files()),
                            ),
                    )
                    .child(action_el)
                    .into_any_element()
            })
            .collect();

        let mut container = div()
            .id("settings-local-ai")
            .flex()
            .flex_col()
            .w_full()
            .child(row(
                "Enable Local AI (MCP)",
                master_detail,
                master_switch,
                &theme,
            ))
            .child(row(
                "Tagged notes",
                format!(
                    "Only notes carrying #{tag} are visible. Permanent delete is never allowed."
                ),
                notes_group,
                &theme,
            ))
            .child(row(
                "Move to Trash",
                format!(
                    "Let AI apps move #{tag} notes to the Trash, see them there, and restore them; you can restore them too. Needs Read & Edit/Create."
                ),
                trash_switch,
                &theme,
            ))
            .child(row(
                "Allowlist tag",
                format!(
                    "Notes without #{tag} are completely hidden, even by ID. Removing #{tag} revokes access immediately."
                ),
                tag_control,
                &theme,
            ));

        if let Some(msg) = self.tag_error {
            container = container.child(
                div()
                    .mt(px(6.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .bg(theme.warning)
                    .text_color(theme.warning_text)
                    .text_size(px(12.))
                    .child(msg),
            );
        }

        container = container
            .child(row(
                "Tasks",
                "Allow listing, creating, and updating Focus tasks.",
                tasks_switch,
                &theme,
            ))
            .child(row(
                "Focus timer",
                "Allow reading timer status and starting, pausing, or stopping sessions.",
                timer_switch,
                &theme,
            ));

        if let Some(err) = error {
            container = container.child(
                div()
                    .mt(px(10.))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(theme.warning)
                    .text_color(theme.warning_text)
                    .text_size(px(12.5))
                    .child(err),
            );
        }

        container = container.child(apps_header);

        if client_rows.is_empty() {
            container = container.child(
                div()
                    .py(px(12.))
                    .text_size(px(12.5))
                    .text_color(theme.faint)
                    .child("No supported AI apps detected yet (Claude Code, Codex, Antigravity, OpenCode, Pi, Claude Desktop, Cursor, Windsurf)."),
            );
        } else {
            container = container.children(client_rows);
        }

        if !enabled {
            container = container.child(
                div()
                    .mt(px(10.))
                    .text_size(px(12.))
                    .text_color(theme.faint)
                    .child(
                        "Turn on Enable Local AI (MCP) above so connected apps can reach Focus.",
                    ),
            );
        }

        if let Some(notice) = &self.client_notice {
            container = container.child(
                div()
                    .mt(px(10.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(theme.selected)
                    .text_size(px(12.))
                    .text_color(theme.text)
                    .child(notice.clone()),
            );
        }

        if let Some(err) = &self.client_error {
            container = container.child(
                div()
                    .mt(px(10.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(theme.warning)
                    .text_size(px(12.))
                    .text_color(theme.warning_text)
                    .child(err.clone()),
            );
        }

        container
    }
}
