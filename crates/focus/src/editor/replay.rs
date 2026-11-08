//! `--replay <file>`: timed pointer, key, and text events fed to the
//! editor's own handlers once the first measuring pass settles. Nothing
//! goes through Windows, so a replay moves no real cursor and needs no
//! foreground.
//!
//! The file is a JSON list. `at` is milliseconds after the replay starts:
//!
//! ```json
//! [
//!   {"at": 0, "key": "ctrl-d"},
//!   {"at": 50, "down": {"page": 1, "x": 120, "y": 300}},
//!   {"at": 60, "move": {"block": 3, "offset": 10, "dx": -4, "dy": 30}},
//!   {"at": 70, "up": {"block": 3, "offset": 10, "dx": -4, "dy": 30}},
//!   {"at": 90, "down": {"page": 1, "x": 120, "y": 300}, "clicks": 2},
//!   {"at": 200, "text": "Hello"},
//!   {"at": 250, "action": "editor::SelectEraser"},
//!   {"at": 300, "wheel": 3},
//!   {"at": 400, "quit": true}
//! ]
//! ```
//!
//! A page point is in page units from that sheet's top-left corner, sheets
//! counted from 1. A character point is `dx`, `dy` from the caret of byte
//! `offset` of block `block`, resolved through the frame of that moment.
//! Either way the view scrolls to show the point first. An `up` moves the
//! pointer there before it releases. Keys go through GPUI's keystroke
//! dispatch, so bindings fire, and text goes through the input handler one
//! character at a time, like typing. An action is dispatched by its name to
//! the focused editor, as a toolbar button does. A wheel step turns the
//! wheel that many notches of three lines, down when positive. Each step
//! prints a line with the wall clock once it has run, so a script can time
//! a kill.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    App, Context, Global, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    OperatingSystem, ScrollDelta, ScrollEvent, Window, point,
};
use serde_json::Value;

use super::DocumentEditor;
use super::layout::Affinity;
use super::surface::{PagePoint, Spot};

/// The steps waiting for the first settled frame. Only `--replay` sets it.
pub struct Replay(Option<Vec<Step>>);

impl Global for Replay {}

impl Replay {
    pub fn new(steps: Vec<Step>) -> Replay {
        Replay(Some(steps))
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Step {
    at: Duration,
    event: Event,
}

#[derive(Clone, PartialEq, Debug)]
enum Event {
    Down(Target, usize),
    Move(Target),
    Up(Target),
    Key(Keystroke),
    Text(String),
    Action(String),
    Wheel(f32),
    Quit,
}

impl Event {
    fn name(&self) -> &'static str {
        match self {
            Event::Down(..) => "down",
            Event::Move(_) => "move",
            Event::Up(_) => "up",
            Event::Key(_) => "key",
            Event::Text(_) => "text",
            Event::Action(_) => "action",
            Event::Wheel(_) => "wheel",
            Event::Quit => "quit",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Target {
    /// From the top-left corner of a sheet, counted from 0.
    Page {
        page: usize,
        x: f32,
        y: f32,
    },
    Char {
        at: Spot,
        dx: f32,
        dy: f32,
    },
}

/// Reads a replay file, or says which step is wrong and why.
pub fn parse(text: &str) -> Result<Vec<Step>, String> {
    let steps: Vec<Value> = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let mut parsed = Vec::with_capacity(steps.len());
    for (ix, step) in steps.iter().enumerate() {
        let step = parse_step(step).map_err(|why| format!("step {ix}: {why}"))?;
        if parsed.last().is_some_and(|last: &Step| step.at < last.at) {
            return Err(format!("step {ix}: at goes back in time"));
        }
        parsed.push(step);
    }
    if let Some(ix) = parsed.iter().position(|step| step.event == Event::Quit)
        && ix + 1 != parsed.len()
    {
        return Err(format!("step {ix}: quit must be the last step"));
    }
    Ok(parsed)
}

fn parse_step(step: &Value) -> Result<Step, String> {
    let at = step["at"].as_u64().ok_or("at must be milliseconds")?;
    let event = if let Some(target) = step.get("down") {
        let clicks = step.get("clicks").map_or(Some(1), Value::as_u64);
        let clicks = clicks
            .filter(|n| *n >= 1)
            .ok_or("clicks must be 1 or more")?;
        Event::Down(parse_target(target)?, clicks as usize)
    } else if let Some(target) = step.get("move") {
        Event::Move(parse_target(target)?)
    } else if let Some(target) = step.get("up") {
        Event::Up(parse_target(target)?)
    } else if let Some(key) = step.get("key") {
        let key = key.as_str().ok_or("key must be a string")?;
        Event::Key(
            Keystroke::parse_with_os(key, OperatingSystem::Windows)
                .map_err(|_| format!("{key:?} is not a keystroke"))?,
        )
    } else if let Some(text) = step.get("text") {
        Event::Text(text.as_str().ok_or("text must be a string")?.to_owned())
    } else if let Some(action) = step.get("action") {
        Event::Action(action.as_str().ok_or("action must be a name")?.to_owned())
    } else if let Some(notches) = step.get("wheel") {
        Event::Wheel(notches.as_f64().ok_or("wheel must be a number")? as f32)
    } else if step.get("quit").is_some() {
        Event::Quit
    } else {
        return Err("no down, move, up, key, text, action, wheel, or quit".into());
    };
    Ok(Step {
        at: Duration::from_millis(at),
        event,
    })
}

fn parse_target(target: &Value) -> Result<Target, String> {
    let number = |name: &str| {
        target
            .get(name)
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .ok_or_else(|| format!("{name} must be a number"))
    };
    let whole = |name: &str| {
        target
            .get(name)
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("{name} must be a whole number"))
    };
    if target.get("page").is_some() {
        let page = whole("page")?.checked_sub(1).ok_or("sheets count from 1")?;
        return Ok(Target::Page {
            page: page as usize,
            x: number("x")?,
            y: number("y")?,
        });
    }
    let offset = u32::try_from(whole("offset")?).map_err(|_| "offset is too large")?;
    Ok(Target::Char {
        at: Spot {
            block: whole("block")? as usize,
            offset,
        },
        dx: number("dx")?,
        dy: number("dy")?,
    })
}

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

/// Starts the replay the first time it is called with steps waiting.
pub fn start(window: &Window, cx: &mut Context<DocumentEditor>) {
    let Some(steps) = cx
        .try_global::<Replay>()
        .is_some()
        .then(|| cx.global_mut::<Replay>().0.take())
        .flatten()
    else {
        return;
    };
    cx.spawn_in(window, async move |editor, cx| {
        let mut last = Duration::ZERO;
        let mut pressed = false;
        for (ix, step) in steps.into_iter().enumerate() {
            // Each step waits its gap after the previous one ran, so a stall
            // never bunches later steps together.
            cx.background_executor()
                .timer(step.at.saturating_sub(last))
                .await;
            last = step.at;
            let name = step.event.name();
            let ran = match step.event {
                Event::Key(keystroke) => cx.update(|window, cx| {
                    window.dispatch_keystroke(keystroke, cx);
                }),
                Event::Text(text) => cx.update(|window, cx| type_text(&text, window, cx)),
                Event::Action(name) => cx.update(|window, cx| match cx.build_action(&name, None) {
                    Ok(action) => window.dispatch_action(action, cx),
                    Err(_) => eprintln!("replay: no action named {name}"),
                }),
                Event::Wheel(notches) => editor.update_in(cx, |editor, window, cx| {
                    editor.replay_wheel(notches, window, cx)
                }),
                Event::Quit => {
                    println!("replay step={ix} quit unix-ms={}", unix_ms());
                    let _ = cx.update(|_, cx| cx.quit());
                    return;
                }
                pointer => {
                    let was = pressed;
                    pressed = match pointer {
                        Event::Down(..) => true,
                        Event::Up(_) => false,
                        _ => pressed,
                    };
                    editor.update_in(cx, |editor, window, cx| {
                        editor.replay_pointer(&pointer, was, window, cx)
                    })
                }
            };
            if ran.is_err() {
                return;
            }
            println!("replay step={ix} {name} unix-ms={}", unix_ms());
        }
    })
    .detach();
}

fn type_text(text: &str, window: &mut Window, cx: &mut App) {
    for ch in text.chars() {
        let ch = ch.to_string();
        let keystroke = Keystroke {
            modifiers: Modifiers::default(),
            key: ch.clone(),
            key_char: Some(ch),
        };
        window.dispatch_keystroke(keystroke, cx);
    }
}

/// Windows scrolls this many lines per wheel notch unless the person
/// changed it.
const LINES_PER_NOTCH: f32 = 3.;

impl DocumentEditor {
    fn replay_wheel(&mut self, notches: f32, window: &mut Window, cx: &mut Context<Self>) {
        let event = ScrollEvent {
            position: self.view.viewport().center(),
            delta: ScrollDelta::Lines(point(0., -notches * LINES_PER_NOTCH)),
            ..ScrollEvent::default()
        };
        self.fresh_frame(window, cx);
        self.scroll_wheel(&event, cx);
    }

    /// The page point a target names in the current frame, or `None` when
    /// its sheet or character isn't there.
    fn replay_target(
        &mut self,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PagePoint> {
        let frame = self.fresh_frame(window, cx);
        match target {
            Target::Page { page, x, y } => frame.sheet_point(page, x, y),
            Target::Char { at, dx, dy } => Some(
                frame
                    .caret_rect(at, Affinity::Downstream)?
                    .origin()
                    .offset([dx, dy]),
            ),
        }
    }

    /// Scrolls the target into view and sends the pointer event to the
    /// handler the mouse would reach. `pressed` is whether the button was
    /// down before this event.
    fn replay_pointer(
        &mut self,
        event: &Event,
        pressed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Event::Down(target, _) | Event::Move(target) | Event::Up(target)) = event else {
            return;
        };
        let Some(at) = self.replay_target(*target, window, cx) else {
            eprintln!("replay: nothing at {target:?}");
            return;
        };
        if !self.view.shows(at) {
            let frame = self.fresh_frame(window, cx);
            self.scroll = frame.capture(self.view.centred_on(at));
            self.fresh_frame(window, cx);
        }
        let position = self.view.to_window(at);
        let modifiers = Modifiers::default();
        match event {
            Event::Down(_, clicks) => {
                let down = MouseDownEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers,
                    click_count: *clicks,
                    first_mouse: false,
                };
                self.mouse_down(&down, window, cx);
            }
            Event::Move(_) | Event::Up(_) => {
                let moved = MouseMoveEvent {
                    position,
                    pressed_button: pressed.then_some(MouseButton::Left),
                    modifiers,
                };
                self.mouse_move(&moved, window, cx);
                if matches!(event, Event::Up(_)) {
                    self.mouse_up(window, cx);
                }
            }
            Event::Key(_) | Event::Text(_) | Event::Action(_) | Event::Wheel(_) | Event::Quit => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replay_file_reads_every_kind_of_step() {
        let steps = parse(
            r#"[
                {"at": 0, "key": "ctrl-d"},
                {"at": 5, "down": {"page": 2, "x": 10, "y": 20.5}, "clicks": 2},
                {"at": 5, "move": {"block": 3, "offset": 7, "dx": -1, "dy": 4}},
                {"at": 9, "up": {"block": 3, "offset": 7, "dx": -1, "dy": 4}},
                {"at": 10, "text": "hé"},
                {"at": 11, "action": "editor::SelectLasso"},
                {"at": 12, "wheel": -2.5},
                {"at": 20, "quit": true}
            ]"#,
        )
        .unwrap();
        let char_at = Target::Char {
            at: Spot {
                block: 3,
                offset: 7,
            },
            dx: -1.,
            dy: 4.,
        };
        assert_eq!(
            steps
                .iter()
                .map(|s| (s.at.as_millis(), s.event.clone()))
                .collect::<Vec<_>>(),
            vec![
                (0, Event::Key(Keystroke::parse("ctrl-d").unwrap())),
                (
                    5,
                    Event::Down(
                        Target::Page {
                            page: 1,
                            x: 10.,
                            y: 20.5
                        },
                        2
                    )
                ),
                (5, Event::Move(char_at)),
                (9, Event::Up(char_at)),
                (10, Event::Text("hé".into())),
                (11, Event::Action("editor::SelectLasso".into())),
                (12, Event::Wheel(-2.5)),
                (20, Event::Quit),
            ]
        );
    }

    #[test]
    fn a_bad_replay_file_names_the_step() {
        let bad = |text: &str| parse(text).unwrap_err();
        assert_eq!(
            bad(r#"[{"at": 1}]"#),
            "step 0: no down, move, up, key, text, action, wheel, or quit"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "action": 3}]"#),
            "step 0: action must be a name"
        );
        assert_eq!(
            bad(r#"[{"at": 5, "key": "a"}, {"at": 4, "key": "b"}]"#),
            "step 1: at goes back in time"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "down": {"page": 0, "x": 1, "y": 1}}]"#),
            "step 0: sheets count from 1"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "quit": true}, {"at": 1, "key": "a"}]"#),
            "step 0: quit must be the last step"
        );
    }
}
