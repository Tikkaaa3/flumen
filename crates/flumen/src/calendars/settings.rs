//! The Calendars section of Settings: each `.ics` link with its state, a
//! field to subscribe to another, and Google Calendar's sign-in with the
//! calendars it shows.

use crate::i18n::{tr, tx};
use flumen_model::{CalendarId, WebUrl};
use gpui::{
    AnyElement, App, Context, Entity, Focusable, Role, Stateful, Subscription, Toggled, Window,
    div, prelude::*, px,
};

use super::Calendars;
use crate::editor::icons;
use crate::keys;
use crate::platform;
use crate::replay::probe;
use crate::report::{CalendarSnapshot, FocusReport};
use crate::settings::{button, detail_text, group, nested, setting_row, tinted_button};
use crate::shell::AppLibrary;
use crate::text_field::{Cancelled, Submitted, TextField};
use crate::theme::Theme;

/// What Flumen does with an account's data, in full.
const PRIVACY_POLICY: &str = "https://flumennote.app/privacy/";

pub struct CalendarSettings {
    calendars: Entity<Calendars>,
    library: Entity<AppLibrary>,
    field: Entity<TextField>,
    /// Whether the **Add .ics link** dialog is open.
    adding: bool,
    refused: Option<&'static str>,
    _subscriptions: Vec<Subscription>,
}

impl CalendarSettings {
    pub fn new(
        calendars: Entity<Calendars>,
        library: Entity<AppLibrary>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| TextField::new(tx("Paste an .ics link"), cx).in_bar(13., 20.));
        let subscriptions = vec![
            cx.observe(&calendars, |_, _, cx| cx.notify()),
            cx.observe(&library, |_, _, cx| cx.notify()),
            cx.subscribe_in(&field, window, |this, _, _: &Submitted, window, cx| {
                this.subscribe(window, cx)
            }),
            cx.subscribe_in(&field, window, |this, _, _: &Cancelled, _, cx| {
                this.close_adding(cx)
            }),
        ];
        CalendarSettings {
            calendars,
            library,
            field,
            adding: false,
            refused: None,
            _subscriptions: subscriptions,
        }
    }

    /// Whether the keys are in the link field, where `Escape` belongs to
    /// the field and must not close the page over a half-typed link.
    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        self.adding || self.field.focus_handle(cx).is_focused(window)
    }

    /// **+ Add .ics link**: the dialog with its field, which takes the keys.
    fn open_adding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.adding = true;
        self.refused = None;
        window.focus(&self.field.focus_handle(cx), cx);
        cx.notify();
    }

    fn close_adding(&mut self, cx: &mut Context<Self>) {
        self.adding = false;
        self.refused = None;
        self.field.update(cx, |field, cx| field.set_text("", cx));
        cx.notify();
    }

    /// Adds the typed link. While the dialog stays open, on a blank or a
    /// refused one, the field has the keys.
    fn subscribe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.field.read(cx).text().to_owned();
        if text.trim().is_empty() {
            window.focus(&self.field.focus_handle(cx), cx);
            return;
        }
        let result = self.calendars.update(cx, |c, cx| c.subscribe(&text, cx));
        self.refused = result.err();
        if self.refused.is_none() {
            self.field.update(cx, |field, cx| field.set_text("", cx));
            self.adding = false;
        } else {
            window.focus(&self.field.focus_handle(cx), cx);
        }
        cx.notify();
    }
}

/// A link's own action, a frameless glyph that lights on hover as `lit`
/// says.
fn icon(
    id: (&'static str, usize),
    glyph: icons::Glyph,
    name: String,
    lit: crate::ui::Lit,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    crate::ui::icon_frame(
        keys::tab_stop(div().id(id), Role::Button, name.clone(), theme),
        crate::ui::H,
        lit,
        theme,
    )
    .tooltip(crate::key_sheet::tooltip(name, &[]))
    .child(probe(id.0, id.1))
    .child(crate::ui::glyph(glyph, crate::ui::ICON))
}

/// A line under a row's name: what it says, or a problem with its probe.
/// A screen reader hears it as it appears.
fn note(text: String, problem: Option<&'static str>, theme: &Theme) -> AnyElement {
    let line = crate::ui::says(
        div().id(gpui::SharedString::from(text.clone())),
        text.clone(),
    );
    match problem {
        Some(name) => line
            .relative()
            .mt(px(2.))
            .px(px(6.))
            .py(px(2.))
            .rounded(px(crate::ui::R1))
            .text_size(px(crate::ui::TEXT_SM))
            .bg(theme.warning)
            .text_color(theme.warning_text)
            .child(probe(name, 0))
            .child(text)
            .into_any_element(),
        None => line.child(detail_text(text, theme)).into_any_element(),
    }
}

fn clock(at: flumen_model::Timestamp) -> String {
    let time = platform::local_time(at);
    format!("{:02}:{:02}", time.hour, time.minute)
}

impl Render for CalendarSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let calendars = self.calendars.read(cx);
        let library = self.library.read(cx);
        let mut report = vec![];
        let mut links: Vec<AnyElement> = vec![];
        let subscribed: Vec<_> = library
            .calendars()
            .into_iter()
            .filter(|c| c.url().is_some())
            .cloned()
            .collect();
        for (ix, calendar) in subscribed.iter().enumerate() {
            let id: CalendarId = calendar.id;
            let status = if calendars.reading(id) {
                tr("Reading\u{2026}").to_owned()
            } else if let Some(problem) = calendars.problem(id) {
                problem.to_owned()
            } else if let Some(at) = calendar.read_at {
                trf!("Read at {time}", time = clock(at))
            } else {
                String::new()
            };
            let problem = calendars.problem(id).is_some() && !calendars.reading(id);
            report.push(format!(
                "ics ix={ix} name={:?} events={} status={:?}",
                calendar.name,
                library.calendar_entries(id).count(),
                status
            ));
            let status = (!status.is_empty()).then(|| {
                let line = detail_text(status.clone(), &theme).id(("calendar-status", ix));
                crate::ui::says(line, status.clone())
                    .relative()
                    .max_w_full()
                    .truncate()
                    .when(problem, |line| {
                        line.self_start()
                            .bg(theme.warning)
                            .text_color(theme.warning_text)
                            .px(px(4.))
                            .rounded(px(crate::ui::R1))
                            .child(probe("calendar-problem", ix))
                    })
                    .into_any_element()
            });
            let actions = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(2.))
                .child(
                    icon(
                        ("calendar-refresh", ix),
                        icons::RESTART,
                        trf!("Read {calendar} now", calendar = calendar.name),
                        crate::ui::Lit::Off,
                        &theme,
                    )
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.calendars.update(cx, |c, cx| c.refresh(id, cx));
                    })),
                )
                .child(
                    icon(
                        ("calendar-remove", ix),
                        icons::menu::TRASH,
                        trf!("Remove {calendar}", calendar = calendar.name),
                        crate::ui::Lit::Danger,
                        &theme,
                    )
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.calendars.update(cx, |c, cx| c.remove(id, cx));
                    })),
                );
            links.push(
                setting_row(
                    div().truncate().child(calendar.name.clone()),
                    status,
                    actions,
                )
                .relative()
                .min_h(px(44.))
                .child(probe("calendar-row", ix))
                .into_any_element(),
            );
        }
        // The design's accent **+ Add .ics link**, which opens a dialog
        // with the field. The button keeps the field's old probe, so a
        // press on it and then typing pastes a link as before.
        let add = tinted_button(
            keys::tab_stop(
                div().id(("calendar-add-link", 0usize)),
                Role::Button,
                tr("Add .ics link"),
                &theme,
            ),
            Some(crate::editor::icons::menu::PLUS),
            &theme,
        )
        .h(px(crate::ui::H))
        .child(probe("calendar-link", 0))
        .child(tr("Add .ics link"))
        .on_click(cx.listener(|this, _, window, cx| this.open_adding(window, cx)));

        let google = &calendars.google;
        let mut rows: Vec<AnyElement> = vec![];
        let can = calendars.can_sign_in();
        let account = |detail: Vec<AnyElement>, control: AnyElement| {
            setting_row(
                tr("Google account"),
                Some(div().flex().flex_col().children(detail).into_any_element()),
                control,
            )
            .into_any_element()
        };
        if can {
            // Google asks that this stands where the person signs in.
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.))
                    .px(px(16.))
                    .py(px(10.))
                    .child(div().flex_1().min_w_0().child(detail_text(
                        tr("Flumen shows your Google events beside your tasks and adds tasks with a date to its own calendar. Your Google data goes only between this PC and Google."),
                        &theme,
                    )))
                    .child(
                        button("google-privacy", tr("Privacy policy"), &theme)
                            .flex_none()
                            .cursor_pointer()
                            .on_click(cx.listener(|_, _, _, cx| open_privacy_policy(cx))),
                    )
                    .into_any_element(),
            );
        }
        // A Mac without a sign-in keeps what came from Google, out of sight.
        let kept = !google.signed_in && library.has_google();
        let kept_note = || {
            note(
                tr("Your Google calendars are kept and come back after you sign in. Until then, tasks don\u{2019}t sync with Google.").into(),
                None,
                &theme,
            )
        };
        let sign_out = || {
            button("google-sign-out", tr("Sign out"), &theme).on_click(
                cx.listener(|this, _, _, cx| this.calendars.update(cx, |c, cx| c.sign_out(cx))),
            )
        };
        if !can {
            let mut detail = vec![note(
                tr("Google sign-in isn\u{2019}t part of this build.").into(),
                None,
                &theme,
            )];
            detail.extend(kept.then(kept_note));
            rows.push(account(
                detail,
                div().children(kept.then(sign_out)).into_any_element(),
            ));
        } else if google.signing_in {
            rows.push(account(
                vec![note(
                    tr("Finish signing in in your browser.").into(),
                    None,
                    &theme,
                )],
                button("google-cancel", tr("Cancel"), &theme)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.calendars.update(cx, |c, cx| c.cancel_sign_in(cx))
                    }))
                    .into_any_element(),
            ));
        } else if !google.signed_in {
            let mut detail = vec![note(tr("Not signed in").into(), None, &theme)];
            if let Some(problem) = &google.sign_in_problem {
                detail = vec![note(problem.clone(), Some("google-problem"), &theme)];
            }
            detail.extend(kept.then(kept_note));
            let sign_in = if kept {
                tr("Sign in again")
            } else {
                tr("Sign in")
            };
            let sign_in = button("google-sign-in", sign_in, &theme)
                .cursor_pointer()
                .on_click(
                    cx.listener(|this, _, _, cx| this.calendars.update(cx, |c, cx| c.sign_in(cx))),
                );
            rows.push(account(
                detail,
                match kept {
                    true => div()
                        .flex()
                        .flex_none()
                        .gap(px(6.))
                        .child(sign_in)
                        .child(sign_out())
                        .into_any_element(),
                    false => sign_in.into_any_element(),
                },
            ));
        } else {
            let email = library
                .google_account()
                .map(|a| a.email.clone())
                .unwrap_or_default();
            let mut detail = vec![note(
                if email.is_empty() {
                    tr("Signed in.").into()
                } else {
                    trf!("Signed in as {email}.", email = email)
                },
                None,
                &theme,
            )];
            let status = if google.syncing {
                Some((tr("Syncing\u{2026}").to_owned(), None))
            } else if let Some(problem) = &google.problem {
                Some((problem.clone(), Some("google-problem")))
            } else {
                google
                    .synced_at
                    .map(|at| (trf!("Synced at {time}", time = clock(at)), None))
            };
            if let Some((text, problem)) = status {
                detail.push(note(text, problem, &theme));
            }
            let needs = google.needs_sign_in;
            let actions = div()
                .flex()
                .flex_none()
                .gap(px(6.))
                .child(if needs {
                    button("google-sign-in", tr("Sign in again"), &theme)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.calendars.update(cx, |c, cx| c.sign_in(cx))
                        }))
                } else {
                    button("google-sync", tr("Sync now"), &theme)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.calendars.update(cx, |c, cx| c.sync_now(cx))
                        }))
                })
                .child(sign_out());
            rows.push(account(detail, actions.into_any_element()));
            let task_name = library.task_calendar().map(|c| c.name.clone());
            let shown: Vec<_> = library
                .calendars()
                .into_iter()
                .filter(|c| c.is_google() && !c.tasks)
                .cloned()
                .collect();
            let count = shown.len();
            for (ix, calendar) in shown.iter().enumerate() {
                let (id, on) = (calendar.id, calendar.shown);
                report.push(format!(
                    "google-calendar ix={ix} name={:?} shown={on}",
                    calendar.name
                ));
                let shows = switch(("google-calendar", ix), calendar.name.clone(), on, &theme)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.calendars.update(cx, |c, cx| c.set_shown(id, !on, cx));
                    }));
                rows.push(nested(
                    div().px(px(16.)).py(px(4.)).child(shows),
                    false,
                    ix + 1 < count,
                    &theme,
                ));
            }
            if let Some(name) = task_name {
                rows.push(
                    div()
                        .px(px(16.))
                        .py(px(10.))
                        .child(note(
                            trf!(
                                "Tasks with a date go to the calendar \u{201c}{name}\u{201d}.",
                                name = name
                            ),
                            None,
                            &theme,
                        ))
                        .into_any_element(),
                );
            }
        }
        report.push(format!(
            "google signed-in={} signing-in={} syncing={} problem={:?} kept={kept}",
            google.signed_in, google.signing_in, google.syncing, google.problem
        ));
        let refused = self
            .refused
            .map(|why| note(why.into(), Some("calendar-refused"), &theme));
        let dialog = self.adding.then(|| {
            let body = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .child(crate::context_menu::dialog_field(
                            &self.field,
                            "calendar-link-field",
                            &theme,
                            window,
                            cx,
                        ))
                        .child(
                            crate::context_menu::dialog_primary(
                                ("calendar-add", 0usize),
                                tr("Save"),
                                &theme,
                            )
                            .child(probe("calendar-add", 0))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.subscribe(window, cx)),
                            ),
                        ),
                )
                .children(refused);
            crate::context_menu::dialog(
                "calendar-link-dialog",
                "calendar-link-dialog",
                tr("Paste an .ics link"),
                body,
                &theme,
                window,
                cx,
                |this: &mut CalendarSettings, _, cx| this.close_adding(cx),
            )
        });
        FocusReport::observe_calendars(
            cx,
            CalendarSnapshot {
                place: "settings",
                lines: report,
            },
        );

        let mut link_rows = links;
        link_rows.push(
            div()
                .flex()
                .px(px(12.))
                .py(px(10.))
                .child(add)
                .into_any_element(),
        );
        let mut all = group(tr("Calendar links"), link_rows, false, &theme);
        all.extend(group(tr("Google Calendar"), rows, true, &theme));
        div()
            .id("settings-calendars")
            .flex()
            .flex_col()
            .children(all)
            .children(dialog)
    }
}

/// Opens the privacy policy in the browser. A replay prints it instead.
fn open_privacy_policy(cx: &App) {
    if crate::replay::probing(cx) {
        println!("link-open url={PRIVACY_POLICY}");
        return;
    }
    let opened = WebUrl::parse(PRIVACY_POLICY)
        .ok_or_else(|| "not a web address".to_owned())
        .and_then(|url| platform::open_link(&url));
    if let Err(error) = opened {
        eprintln!("flumen: opening the privacy policy failed: {error}");
    }
}

/// A row with a switch, for a Google calendar that shows or not.
fn switch(
    id: (&'static str, usize),
    label: String,
    on: bool,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    let hover = theme.hover;
    keys::tab_stop(div().id(id), Role::Switch, label.clone(), theme)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .relative()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(20.))
        .h(px(36.))
        .px(px(6.))
        .mx(px(-6.))
        .rounded(px(6.))
        .text_size(px(13.5))
        .hover(move |s| s.bg(hover))
        .child(probe(id.0, id.1))
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(crate::focus_page::switch(on, theme))
}
