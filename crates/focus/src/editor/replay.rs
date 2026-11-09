//! `--replay <file>`: timed pointer, key, and text events fed to the
//! editor's own handlers once the first measuring pass settles. Nothing
//! goes through Windows, so a replay moves no real cursor and needs no
//! foreground. The real mouse reaches no handler while a replay runs.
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
//!   {"at": 310, "wheel": -1, "ctrl": true, "over": {"x": 200, "y": 150}},
//!   {"at": 320, "touchpad": {"dx": -40, "dy": 12.5}},
//!   {"at": 330, "pinch": 0.1, "over": {"x": 200, "y": 150}},
//!   {"at": 340, "pinch": "end", "over": {"x": 200, "y": 150}},
//!   {"at": 350, "hold": "space"},
//!   {"at": 360, "down": {"x": 400, "y": 300}, "button": "middle"},
//!   {"at": 370, "release": "space"},
//!   {"at": 380, "blur": true},
//!   {"at": 385, "compose": "かな", "range": [0, 3], "selected": [2, 2]},
//!   {"at": 390, "commit": "仮名"},
//!   {"at": 400, "quit": true}
//! ]
//! ```
//!
//! A page point is in page units from that sheet's top-left corner, sheets
//! counted from 1. A character point is `dx`, `dy` from the caret of byte
//! `offset` of block `block`, resolved through the frame of that moment.
//! Either way the view scrolls to show the point first, and on a canvas it
//! pans to show a character point. A view point is in
//! window pixels from the editor view's top-left corner, wherever the view
//! is. An `up` moves the pointer there before it releases. A `button` is
//! `left`, the default, or `middle`. Keys go through GPUI's keystroke
//! dispatch, so bindings fire, and text goes through the input handler one
//! character at a time, like typing. `hold` presses a key without releasing
//! it, and `release` lets it go. An action is dispatched by its name to the
//! focused editor, as a toolbar button does. `blur` takes focus from the
//! editor, as clicking elsewhere does. `compose` and `commit` call the
//! text input handler as an IME does: `compose` marks text, replacing
//! `range` if given, else the composition or the selection, and selects
//! `selected` within it; `commit` replaces the same way and ends the
//! composition. Ranges are UTF-16 offsets in the string the IME sees.
//!
//! A wheel step turns the wheel that many notches of three lines, down when
//! positive, with `shift` and `ctrl` held when they are true. `shift` turns
//! it sideways, as the Windows backend reports it. A touchpad step pans by
//! exact pixels. A pinch step scales by 1 plus its number around `over`,
//! starting a pinch if none is running, and `"pinch": "end"` ends it.
//! `over` is a view point and defaults to the view's centre. Each step
//! prints a line with the wall clock once it has run, so a script can time
//! a kill.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use std::ops::Range;

use gpui::{
    App, Context, EntityInputHandler, Global, KeyUpEvent, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, OperatingSystem, PinchEvent, Pixels, PlatformInput, Point,
    ScrollDelta, ScrollEvent, TouchPhase, Window, point, px,
};
use serde_json::Value;

use super::layout::Affinity;
use super::surface::{PagePoint, PageRect, Spot};
use super::{DocumentEditor, LINES_PER_NOTCH};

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
    Down(Target, usize, MouseButton),
    Move(Target),
    Up(Target, MouseButton),
    Key(Keystroke),
    Hold(Keystroke),
    Release(Keystroke),
    Text(String),
    Action(String),
    Wheel(Wheel),
    Pinch(Option<f32>, Option<[f32; 2]>),
    Blur,
    Compose {
        text: String,
        range: Option<Range<usize>>,
        selected: Option<Range<usize>>,
    },
    Commit {
        text: String,
        range: Option<Range<usize>>,
    },
    Quit,
}

/// A wheel turn or a touchpad pan, and where the pointer is.
#[derive(Clone, PartialEq, Debug)]
struct Wheel {
    turn: Turn,
    shift: bool,
    ctrl: bool,
    over: Option<[f32; 2]>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Turn {
    Notches(f32),
    Exact([f32; 2]),
}

impl Event {
    fn name(&self) -> &'static str {
        match self {
            Event::Down(..) => "down",
            Event::Move(_) => "move",
            Event::Up(..) => "up",
            Event::Key(_) => "key",
            Event::Hold(_) => "hold",
            Event::Release(_) => "release",
            Event::Text(_) => "text",
            Event::Action(_) => "action",
            Event::Wheel(wheel) => match wheel.turn {
                Turn::Notches(_) => "wheel",
                Turn::Exact(_) => "touchpad",
            },
            Event::Pinch(..) => "pinch",
            Event::Blur => "blur",
            Event::Compose { .. } => "compose",
            Event::Commit { .. } => "commit",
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
    /// Window pixels from the view's top-left corner.
    View {
        x: f32,
        y: f32,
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
    let keystroke = |key: &Value| {
        let key = key.as_str().ok_or("a key must be a string")?;
        Keystroke::parse_with_os(key, OperatingSystem::Windows)
            .map_err(|_| format!("{key:?} is not a keystroke"))
    };
    let flag = |name: &str| step.get(name).is_some_and(|v| v.as_bool() == Some(true));
    let over = step.get("over").map(parse_view_point).transpose()?;
    let event = if let Some(target) = step.get("down") {
        let clicks = step.get("clicks").map_or(Some(1), Value::as_u64);
        let clicks = clicks
            .filter(|n| *n >= 1)
            .ok_or("clicks must be 1 or more")?;
        Event::Down(parse_target(target)?, clicks as usize, parse_button(step)?)
    } else if let Some(target) = step.get("move") {
        Event::Move(parse_target(target)?)
    } else if let Some(target) = step.get("up") {
        Event::Up(parse_target(target)?, parse_button(step)?)
    } else if let Some(key) = step.get("key") {
        Event::Key(keystroke(key)?)
    } else if let Some(key) = step.get("hold") {
        Event::Hold(keystroke(key)?)
    } else if let Some(key) = step.get("release") {
        Event::Release(keystroke(key)?)
    } else if let Some(text) = step.get("text") {
        Event::Text(text.as_str().ok_or("text must be a string")?.to_owned())
    } else if let Some(action) = step.get("action") {
        Event::Action(action.as_str().ok_or("action must be a name")?.to_owned())
    } else if let Some(notches) = step.get("wheel") {
        Event::Wheel(Wheel {
            turn: Turn::Notches(notches.as_f64().ok_or("wheel must be a number")? as f32),
            shift: flag("shift"),
            ctrl: flag("ctrl"),
            over,
        })
    } else if let Some(pan) = step.get("touchpad") {
        let number = |name: &str| {
            pan.get(name)
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .ok_or_else(|| format!("touchpad {name} must be a number"))
        };
        Event::Wheel(Wheel {
            turn: Turn::Exact([number("dx")?, number("dy")?]),
            shift: false,
            ctrl: flag("ctrl"),
            over,
        })
    } else if let Some(pinch) = step.get("pinch") {
        let by = match pinch.as_str() {
            Some("end") => None,
            _ => Some(pinch.as_f64().ok_or("pinch must be a number or \"end\"")? as f32),
        };
        Event::Pinch(by, over)
    } else if step.get("blur").is_some() {
        Event::Blur
    } else if let Some(text) = step.get("compose") {
        Event::Compose {
            text: text.as_str().ok_or("compose must be a string")?.to_owned(),
            range: parse_range(step, "range")?,
            selected: parse_range(step, "selected")?,
        }
    } else if let Some(text) = step.get("commit") {
        Event::Commit {
            text: text.as_str().ok_or("commit must be a string")?.to_owned(),
            range: parse_range(step, "range")?,
        }
    } else if step.get("quit").is_some() {
        Event::Quit
    } else {
        return Err(
            "no down, move, up, key, hold, release, text, action, wheel, touchpad, \
                    pinch, blur, compose, commit, or quit"
                .into(),
        );
    };
    Ok(Step {
        at: Duration::from_millis(at),
        event,
    })
}

/// An optional `[start, end]` of UTF-16 offsets.
fn parse_range(step: &Value, name: &str) -> Result<Option<Range<usize>>, String> {
    let Some(range) = step.get(name) else {
        return Ok(None);
    };
    let bad = || format!("{name} must be [start, end] with start <= end");
    let ends: Vec<usize> = range
        .as_array()
        .ok_or_else(bad)?
        .iter()
        .map(|v| v.as_u64().map(|v| v as usize))
        .collect::<Option<_>>()
        .ok_or_else(bad)?;
    match ends[..] {
        [start, end] if start <= end => Ok(Some(start..end)),
        _ => Err(bad()),
    }
}

fn parse_button(step: &Value) -> Result<MouseButton, String> {
    match step.get("button").map(|b| b.as_str()) {
        None | Some(Some("left")) => Ok(MouseButton::Left),
        Some(Some("middle")) => Ok(MouseButton::Middle),
        Some(_) => Err("button must be left or middle".into()),
    }
}

fn parse_view_point(at: &Value) -> Result<[f32; 2], String> {
    let number = |name: &str| {
        at.get(name)
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .ok_or_else(|| format!("{name} must be a number"))
    };
    Ok([number("x")?, number("y")?])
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
    if target.get("block").is_none() && target.get("x").is_some() {
        let [x, y] = parse_view_point(target)?;
        return Ok(Target::View { x, y });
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
        let mut pressed = None;
        let mut pinching = false;
        for (ix, step) in steps.into_iter().enumerate() {
            // Each step waits its gap after the previous one ran, so a stall
            // never bunches later steps together.
            cx.background_executor()
                .timer(step.at.saturating_sub(last))
                .await;
            last = step.at;
            let name = step.event.name();
            let ran = match step.event {
                Event::Key(keystroke) | Event::Hold(keystroke) => cx.update(|window, cx| {
                    window.dispatch_keystroke(keystroke, cx);
                }),
                Event::Release(keystroke) => cx.update(|window, cx| {
                    window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
                }),
                Event::Text(text) => cx.update(|window, cx| type_text(&text, window, cx)),
                Event::Action(name) => cx.update(|window, cx| match cx.build_action(&name, None) {
                    Ok(action) => window.dispatch_action(action, cx),
                    Err(_) => eprintln!("replay: no action named {name}"),
                }),
                Event::Wheel(wheel) => editor.update_in(cx, |editor, window, cx| {
                    editor.replay_wheel(&wheel, window, cx)
                }),
                Event::Blur => cx.update(|window, cx| window.blur(cx)),
                Event::Compose {
                    text,
                    range,
                    selected,
                } => editor.update_in(cx, |editor, window, cx| {
                    editor.replace_and_mark_text_in_range(range, &text, selected, window, cx)
                }),
                Event::Commit { text, range } => editor.update_in(cx, |editor, window, cx| {
                    editor.replace_text_in_range(range, &text, window, cx)
                }),
                Event::Pinch(by, over) => {
                    let started = pinching;
                    pinching = by.is_some();
                    editor.update_in(cx, |editor, window, cx| {
                        editor.replay_pinch(by, over, started, window, cx)
                    })
                }
                Event::Quit => {
                    println!("replay step={ix} quit unix-ms={}", unix_ms());
                    let _ = cx.update(|_, cx| cx.quit());
                    return;
                }
                pointer => {
                    let was = pressed;
                    pressed = match pointer {
                        Event::Down(_, _, button) => Some(button),
                        Event::Up(..) => None,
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

impl DocumentEditor {
    /// The window position of a view point, or the view's centre.
    fn replay_over(&self, over: Option<[f32; 2]>) -> Point<Pixels> {
        let viewport = self.view.viewport();
        match over {
            Some([x, y]) => viewport.origin + point(px(x), px(y)),
            None => viewport.center(),
        }
    }

    fn replay_wheel(&mut self, wheel: &Wheel, window: &mut Window, cx: &mut Context<Self>) {
        let delta = match wheel.turn {
            Turn::Notches(notches) if wheel.shift => {
                ScrollDelta::Lines(point(-notches * LINES_PER_NOTCH, 0.))
            }
            Turn::Notches(notches) => ScrollDelta::Lines(point(0., -notches * LINES_PER_NOTCH)),
            Turn::Exact([dx, dy]) => ScrollDelta::Pixels(point(px(dx), px(dy))),
        };
        let event = ScrollEvent {
            position: self.replay_over(wheel.over),
            delta,
            modifiers: Modifiers {
                shift: wheel.shift,
                control: wheel.ctrl,
                ..Modifiers::default()
            },
            ..ScrollEvent::default()
        };
        self.fresh_frame(window, cx);
        self.scroll_wheel(&event, cx);
    }

    /// One pinch event, after a start when none is running.
    fn replay_pinch(
        &mut self,
        by: Option<f32>,
        over: Option<[f32; 2]>,
        running: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.fresh_frame(window, cx);
        let position = self.replay_over(over);
        let event = |delta, phase| PinchEvent {
            position,
            delta,
            modifiers: Modifiers::default(),
            phase,
        };
        match by {
            Some(delta) => {
                if !running {
                    self.pinch(&event(0., TouchPhase::Started), cx);
                }
                self.pinch(&event(delta, TouchPhase::Moved), cx);
            }
            None => self.pinch(&event(0., TouchPhase::Ended), cx),
        }
    }

    /// The window position a target names in the current frame, after
    /// scrolling a page or character point into view, or `None` when its
    /// sheet or character isn't there.
    fn replay_target(
        &mut self,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Point<Pixels>> {
        let frame = self.fresh_frame(window, cx);
        let at: PagePoint = match target {
            Target::View { x, y } => return Some(self.replay_over(Some([x, y]))),
            Target::Page { page, x, y } => frame.sheet_point(page, x, y)?,
            Target::Char { at, dx, dy } => frame
                .caret_rect(at, Affinity::Downstream)?
                .origin()
                .offset([dx, dy]),
        };
        if self.canvas.is_some() {
            if let Some(rect) = PageRect::around([at]) {
                self.on_canvas(cx, |canvas, viewport| canvas.view.reveal(rect, viewport));
                self.fresh_frame(window, cx);
            }
        } else if !self.view.shows(at) {
            self.scroll = frame.capture(self.view.centred_on(at));
            self.fresh_frame(window, cx);
        }
        Some(self.view.to_window(at))
    }

    /// Sends the pointer event to the handler the mouse would reach.
    /// `pressed` is the button that was down before this event.
    fn replay_pointer(
        &mut self,
        event: &Event,
        pressed: Option<MouseButton>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Event::Down(target, ..) | Event::Move(target) | Event::Up(target, _)) = event else {
            return;
        };
        let Some(position) = self.replay_target(*target, window, cx) else {
            eprintln!("replay: nothing at {target:?}");
            return;
        };
        let modifiers = Modifiers::default();
        match event {
            Event::Down(_, clicks, button) => {
                let down = MouseDownEvent {
                    button: *button,
                    position,
                    modifiers,
                    click_count: *clicks,
                    first_mouse: false,
                };
                match button {
                    MouseButton::Left => self.mouse_down(&down, window, cx),
                    _ => self.canvas_middle_down(position, cx),
                }
            }
            Event::Move(_) | Event::Up(..) => {
                let moved = MouseMoveEvent {
                    position,
                    pressed_button: pressed,
                    modifiers,
                };
                self.mouse_move(&moved, window, cx);
                match event {
                    Event::Up(_, MouseButton::Left) => self.mouse_up(window, cx),
                    Event::Up(..) => self.canvas_middle_up(cx),
                    _ => {}
                }
            }
            _ => {}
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
                {"at": 13, "wheel": 1, "shift": true},
                {"at": 14, "wheel": -1, "ctrl": true, "over": {"x": 200, "y": 150.5}},
                {"at": 15, "touchpad": {"dx": -40, "dy": 12.5}},
                {"at": 16, "pinch": 0.1, "over": {"x": 1, "y": 2}},
                {"at": 17, "pinch": "end"},
                {"at": 18, "hold": "space"},
                {"at": 19, "down": {"x": 400, "y": 300}, "button": "middle"},
                {"at": 19, "up": {"x": 300, "y": 250}, "button": "middle"},
                {"at": 19, "release": "space"},
                {"at": 19, "blur": true},
                {"at": 19, "compose": "かな", "range": [0, 3], "selected": [2, 2]},
                {"at": 19, "commit": "仮名"},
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
        let wheel = |turn, shift, ctrl, over| {
            Event::Wheel(Wheel {
                turn,
                shift,
                ctrl,
                over,
            })
        };
        let space = Keystroke::parse("space").unwrap();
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
                        2,
                        MouseButton::Left
                    )
                ),
                (5, Event::Move(char_at)),
                (9, Event::Up(char_at, MouseButton::Left)),
                (10, Event::Text("hé".into())),
                (11, Event::Action("editor::SelectLasso".into())),
                (12, wheel(Turn::Notches(-2.5), false, false, None)),
                (13, wheel(Turn::Notches(1.), true, false, None)),
                (
                    14,
                    wheel(Turn::Notches(-1.), false, true, Some([200., 150.5]))
                ),
                (15, wheel(Turn::Exact([-40., 12.5]), false, false, None)),
                (16, Event::Pinch(Some(0.1), Some([1., 2.]))),
                (17, Event::Pinch(None, None)),
                (18, Event::Hold(space.clone())),
                (
                    19,
                    Event::Down(Target::View { x: 400., y: 300. }, 1, MouseButton::Middle)
                ),
                (
                    19,
                    Event::Up(Target::View { x: 300., y: 250. }, MouseButton::Middle)
                ),
                (19, Event::Release(space)),
                (19, Event::Blur),
                (
                    19,
                    Event::Compose {
                        text: "かな".into(),
                        range: Some(0..3),
                        selected: Some(2..2),
                    }
                ),
                (
                    19,
                    Event::Commit {
                        text: "仮名".into(),
                        range: None
                    }
                ),
                (20, Event::Quit),
            ]
        );
    }

    #[test]
    fn a_bad_replay_file_names_the_step() {
        let bad = |text: &str| parse(text).unwrap_err();
        assert_eq!(
            bad(r#"[{"at": 1}]"#),
            "step 0: no down, move, up, key, hold, release, text, action, wheel, touchpad, \
             pinch, blur, compose, commit, or quit"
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
        assert_eq!(
            bad(r#"[{"at": 0, "down": {"x": 1, "y": 1}, "button": "right"}]"#),
            "step 0: button must be left or middle"
        );
        assert_eq!(
            bad(r#"[{"at": 0, "pinch": "start"}]"#),
            "step 0: pinch must be a number or \"end\""
        );
        assert_eq!(
            bad(r#"[{"at": 0, "compose": "a", "range": [3, 1]}]"#),
            "step 0: range must be [start, end] with start <= end"
        );
    }
}
