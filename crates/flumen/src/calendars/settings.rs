//! The Calendars section of Settings: each `.ics` link with its state, a
//! field to subscribe to another, and Google Calendar's sign-in with the
//! calendars it shows.

use flumen_model::CalendarId;
use gpui::{
    AnyElement, App, Context, Entity, Focusable, Role, Stateful, Subscription, Toggled, Window,
    div, prelude::*, px,
};

use super::Calendars;
use crate::keys;
use crate::platform::{self, CAPTION_FONT, GLYPH_ADD, GLYPH_DELETE};
use crate::replay::probe;
use crate::settings::{button, button_frame, detail_text, group, nested, setting_row};
use crate::report::{CalendarSnapshot, FocusReport};
use crate::shell::AppLibrary;
use crate::text_field::{Submitted, TextField};
use crate::theme::Theme;

const GLYPH_REFRESH: &str = "\u{E72C}";

pub struct CalendarSettings {
    calendars: Entity<Calendars>,
    library: Entity<AppLibrary>,
    field: Entity<TextField>,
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
        let field = cx.new(|cx| TextField::new("Paste an .ics link", cx).compact());
        let subscriptions = vec![
            cx.observe(&calendars, |_, _, cx| cx.notify()),
            cx.observe(&library, |_, _, cx| cx.notify()),
            cx.subscribe_in(&field, window, |this, _, _: &Submitted, _, cx| {
                this.subscribe(cx)
            }),
        ];
        CalendarSettings {
            calendars,
            library,
            field,
            refused: None,
            _subscriptions: subscriptions,
        }
    }

    /// Whether the keys are in the link field, where `Escape` belongs to
    /// the field and must not close the page over a half-typed link.
    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        self.field.focus_handle(cx).is_focused(window)
    }

    fn subscribe(&mut self, cx: &mut Context<Self>) {
        let text = self.field.read(cx).text().to_owned();
        if text.trim().is_empty() {
            return;
        }
        let result = self.calendars.update(cx, |c, cx| c.subscribe(&text, cx));
        self.refused = result.err();
        if self.refused.is_none() {
            self.field.update(cx, |field, cx| field.set_text("", cx));
        }
        cx.notify();
    }
}

/// A link's own action, a frameless glyph that lights on hover.
fn icon(
    id: (&'static str, usize),
    glyph: &'static str,
    name: String,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    let (hover, text) = (theme.hover, theme.text);
    keys::tab_stop(div().id(id), Role::Button, name, theme)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(28.))
        .rounded(px(6.))
        .font_family(CAPTION_FONT)
        .text_size(px(12.))
        .text_color(theme.muted)
        .hover(move |s| s.bg(hover).text_color(text))
        .child(probe(id.0, id.1))
        .child(glyph)
}

/// A line under a row's name: what it says, or a problem with its probe.
fn note(text: String, problem: Option<&'static str>, theme: &Theme) -> AnyElement {
    match problem {
        Some(name) => div()
            .relative()
            .mt(px(2.))
            .px(px(6.))
            .py(px(2.))
            .rounded(px(4.))
            .text_size(px(12.))
            .bg(theme.warning)
            .text_color(theme.warning_text)
            .child(probe(name, 0))
            .child(text)
            .into_any_element(),
        None => detail_text(text, theme).into_any_element(),
    }
}

fn clock(at: flumen_model::Timestamp) -> String {
    let time = platform::local_time(at);
    format!("{:02}:{:02}", time.hour, time.minute)
}

impl Render for CalendarSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                "Reading\u{2026}".to_owned()
            } else if let Some(problem) = calendars.problem(id) {
                problem.to_owned()
            } else if let Some(at) = calendar.read_at {
                format!("Read at {}", clock(at))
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
                detail_text(status.clone(), &theme)
                    .relative()
                    .max_w_full()
                    .truncate()
                    .when(problem, |line| {
                        line.self_start()
                            .bg(theme.warning)
                            .text_color(theme.warning_text)
                            .px(px(4.))
                            .rounded(px(3.))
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
                        GLYPH_REFRESH,
                        format!("Read {} now", calendar.name),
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
                        GLYPH_DELETE,
                        format!("Remove {}", calendar.name),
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
        let add = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .py(px(8.))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .child(self.field.clone())
                    .child(probe("calendar-link", 0)),
            )
            .child(
                button_frame(
                    keys::tab_stop(
                        div().id(("calendar-add", 0usize)),
                        Role::Button,
                        "Subscribe to the link",
                        &theme,
                    ),
                    true,
                    &theme,
                )
                .w(px(30.))
                .px_0()
                .font_family(CAPTION_FONT)
                .text_size(px(12.))
                .child(probe("calendar-add", 0))
                .child(GLYPH_ADD)
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.subscribe(cx))),
            );

        let google = &calendars.google;
        let mut rows: Vec<AnyElement> = vec![];
        let can = calendars.can_sign_in();
        let account = |detail: Vec<AnyElement>, control: AnyElement| {
            setting_row(
                "Google account",
                Some(div().flex().flex_col().children(detail).into_any_element()),
                control,
            )
            .into_any_element()
        };
        if !can {
            rows.push(account(
                vec![note(
                    "Google sign-in isn\u{2019}t part of this build.".into(),
                    None,
                    &theme,
                )],
                div().into_any_element(),
            ));
        } else if google.signing_in {
            rows.push(account(
                vec![note(
                    "Finish signing in in your browser.".into(),
                    None,
                    &theme,
                )],
                button("google-cancel", "Cancel", &theme)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.calendars.update(cx, |c, cx| c.cancel_sign_in(cx))
                    }))
                    .into_any_element(),
            ));
        } else if !google.signed_in {
            let mut detail = vec![note("Not signed in.".into(), None, &theme)];
            if let Some(problem) = &google.sign_in_problem {
                detail = vec![note(problem.clone(), Some("google-problem"), &theme)];
            }
            rows.push(account(
                detail,
                button("google-sign-in", "Sign in to Google Calendar", &theme)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.calendars.update(cx, |c, cx| c.sign_in(cx))
                    }))
                    .into_any_element(),
            ));
        } else {
            let email = library
                .google_account()
                .map(|a| a.email.clone())
                .unwrap_or_default();
            let mut detail = vec![note(
                if email.is_empty() {
                    "Signed in.".into()
                } else {
                    format!("Signed in as {email}.")
                },
                None,
                &theme,
            )];
            let status = if google.syncing {
                Some(("Syncing\u{2026}".to_owned(), None))
            } else if let Some(problem) = &google.problem {
                Some((problem.clone(), Some("google-problem")))
            } else {
                google
                    .synced_at
                    .map(|at| (format!("Synced at {}", clock(at)), None))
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
                    button("google-sign-in", "Sign in again", &theme)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.calendars.update(cx, |c, cx| c.sign_in(cx))
                        }))
                } else {
                    button("google-sync", "Sync now", &theme)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.calendars.update(cx, |c, cx| c.sync_now(cx))
                        }))
                })
                .child(
                    button("google-sign-out", "Sign out", &theme).on_click(cx.listener(
                        |this, _, _, cx| this.calendars.update(cx, |c, cx| c.sign_out(cx)),
                    )),
                );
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
                rows.push(nested(
                    switch(("google-calendar", ix), calendar.name.clone(), on, &theme)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.calendars.update(cx, |c, cx| c.set_shown(id, !on, cx));
                        })),
                    false,
                    ix + 1 < count,
                    &theme,
                ));
            }
            if let Some(name) = task_name {
                rows.push(
                    note(
                        format!("Tasks with a date go to the calendar \u{201c}{name}\u{201d}."),
                        None,
                        &theme,
                    )
                    .into_any_element(),
                );
                rows.push(div().h(px(6.)).into_any_element());
            }
        }
        report.push(format!(
            "google signed-in={} signing-in={} syncing={} problem={:?}",
            google.signed_in, google.signing_in, google.syncing, google.problem
        ));
        let refused = self
            .refused
            .map(|why| note(why.into(), Some("calendar-refused"), &theme));
        FocusReport::observe_calendars(
            cx,
            CalendarSnapshot {
                place: "settings",
                lines: report,
            },
        );

        let mut link_rows = links;
        link_rows.push(add.into_any_element());
        link_rows.extend(refused);
        let mut all = group("Calendar links", link_rows, false, &theme);
        all.extend(group("Google Calendar", rows, true, &theme));
        div()
            .id("settings-calendars")
            .flex()
            .flex_col()
            .children(all)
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
