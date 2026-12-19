//! The picker owns all unchecked text. Only a deliberate Share publishes
//! selections, once, to the caller holding the unguessable review key.
use super::{
    Call, Reply,
    setup::{Found, secret_or_address},
    text,
};
use crate::{i18n::tr, theme::Theme};
use gpui::{
    App, Bounds, Context, TitlebarOptions, Window, WindowBounds, WindowOptions, div, prelude::*,
    px, size,
};
use serde_json::json;
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

type Lines = Vec<(String, String)>;
enum ResultState {
    Waiting,
    Closed,
    Sent(Lines),
}
struct Session {
    owner: (String, Option<String>),
    key: String,
    started: Instant,
    result: Rc<RefCell<ResultState>>,
}
impl gpui::Global for Session {}

fn collect(session: &Session, owner: (String, Option<String>), key: &str) -> Reply {
    if session.owner != owner || session.key != key {
        return Err("Unknown review key".into());
    }
    let mut result = session.result.borrow_mut();
    if matches!(*result, ResultState::Waiting) {
        return Ok(text(
            json!({"review":"waiting","tell_user":"Finish choosing in Flumen before continuing."}),
        ));
    }
    let mut files = std::collections::BTreeMap::<String, Vec<String>>::new();
    if let ResultState::Sent(lines) = std::mem::replace(&mut *result, ResultState::Closed) {
        for (file, line) in lines {
            if !secret_or_address(&line) {
                files.entry(file).or_default().push(line);
            }
        }
    }
    Ok(text(json!({"found":files})))
}

pub(super) fn review(cx: &mut App, call: &Call, key: &str, found: Found) -> Reply {
    let owner = (call.client.caller_key(), call.client.cwd.clone());
    if let Some(session) = cx.try_global::<Session>()
        && session.started.elapsed() < Duration::from_secs(600)
    {
        if key != "open" {
            return collect(session, owner, key);
        }
        if !matches!(*session.result.borrow(), ResultState::Closed) {
            return Err("Finish the current preference review in Flumen first".into());
        }
    }
    if key != "open" {
        return Err("Expired review. Ask before opening a new one.".into());
    }
    let lines: Lines = found
        .files
        .into_iter()
        .flat_map(|(file, lines)| lines.into_iter().map(move |line| (file.clone(), line)))
        .collect();
    if lines.is_empty() {
        return Ok(text(json!({"found":{}})));
    }
    let result = Rc::new(RefCell::new(ResultState::Waiting));
    let picker = Picker {
        selected: vec![false; lines.len()],
        lines,
        app: call.client.known_name(),
        result: result.clone(),
    };
    let bounds = Bounds::centered(None, size(px(640.), px(520.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Flumen".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        |_, cx| cx.new(|_| picker),
    )
    .map_err(|_| "Could not open the preference review in Flumen")?;
    let key = crate::mcp::settings::random_token();
    cx.set_global(Session {
        owner,
        key: key.clone(),
        started: Instant::now(),
        result,
    });
    cx.activate(true);
    Ok(text(
        json!({"key":key,"tell_user":"Choose preferences in Flumen, then tell me when done. The key expires in ten minutes."}),
    ))
}

struct Picker {
    selected: Vec<bool>,
    lines: Lines,
    app: String,
    result: Rc<RefCell<ResultState>>,
}
impl Picker {
    fn send(&self) {
        let selected = self
            .lines
            .iter()
            .zip(&self.selected)
            .filter(|(_, on)| **on)
            .map(|(line, _)| line.clone())
            .collect();
        self.result.replace(ResultState::Sent(selected));
    }
}
impl Drop for Picker {
    fn drop(&mut self) {
        if matches!(*self.result.borrow(), ResultState::Waiting) {
            self.result.replace(ResultState::Closed);
        }
    }
}
impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let count = self.selected.iter().filter(|v| **v).count();
        let label = super::locale::labels(crate::i18n::current().english_name()).share;
        let mut list = div().id("options").flex_1().min_h_0().overflow_y_scroll();
        for (i, (source, line)) in self.lines.iter().enumerate() {
            let mark = if self.selected[i] { "☑" } else { "☐" };
            list = list.child(
                div()
                    .id(("option", i))
                    .cursor_pointer()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.ink.opacity(0.15))
                    .child(format!("{mark}  {line}"))
                    .child(div().text_sm().opacity(0.72).child(source.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.selected[i] || count < 15 {
                            this.selected[i] = !this.selected[i];
                            cx.notify();
                        }
                    })),
            );
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .p_4()
            .gap_3()
            .bg(theme.sheet)
            .text_color(theme.ink)
            .map(crate::ui::root_font)
            .child(format!("{label} → {}", self.app))
            .child(list)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(
                        div()
                            .id("cancel")
                            .cursor_pointer()
                            .p_2()
                            .child(tr("Cancel"))
                            .on_click(|_, window, _| window.remove_window()),
                    )
                    .child(
                        div()
                            .id("send")
                            .cursor_pointer()
                            .p_2()
                            .bg(theme.ink)
                            .text_color(theme.sheet)
                            .rounded_md()
                            .child(format!("{label} ({count}/15)"))
                            .on_click(cx.listener(|this, _, window, _| {
                                this.send();
                                window.remove_window();
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_selected_safe_lines_reach_one_caller_once() {
        let owner = ("test|cli".to_owned(), None);
        let session = Session {
            owner: owner.clone(),
            key: "test-key".into(),
            started: Instant::now(),
            result: Rc::new(RefCell::new(ResultState::Waiting)),
        };
        assert!(
            collect(&session, owner.clone(), "test-key").unwrap()[0]
                .to_string()
                .contains("waiting")
        );
        let picker = Picker {
            selected: vec![true, false, true],
            lines: vec![
                ("file".into(), "Türkçe yaz.".into()),
                ("file".into(), "Do not share this".into()),
                ("file".into(), "Moje hasło to kotek".into()),
            ],
            app: "Test".into(),
            result: session.result.clone(),
        };
        picker.send();
        drop(picker);
        assert!(collect(&session, ("other".into(), None), "test-key").is_err());
        assert!(collect(&session, owner.clone(), "wrong").is_err());
        let reply = collect(&session, owner.clone(), "test-key").unwrap()[0].to_string();
        assert!(
            reply.contains("Türkçe yaz.")
                && !reply.contains("kotek")
                && !reply.contains("Do not share")
        );
        assert!(
            !collect(&session, owner, "test-key").unwrap()[0]
                .to_string()
                .contains("Türkçe")
        );
    }
}
