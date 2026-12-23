//! The companion's bar: one slim line at the top centre of the screen that
//! captures a thought, flashcards, a task, a checklist, a list, or code,
//! swaps to the timer, and shrinks into a short confirmation once it has
//! saved. It opens fresh each time. `Enter` or a click elsewhere saves
//! what it holds, and `Esc` throws it away.
//!
//! The window is a fixed size and never resizes. What shows of it is its
//! region, which the bar sets from its own layout each time that changes,
//! so a click beside the bar goes to the window under it.

use crate::i18n::{tr, trc, tx};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use flumen_model::{Page, Phase, SpaceId, TagName};
use gpui::{
    AnyElement, AnyView, App, Context, Entity, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    Role, SharedString, TextRun, WeakEntity, Window, canvas, div, prelude::*, px,
};

use super::glass::{self, Glass, Mark, Tween};
use super::prefs;
use super::quick::{
    self, Act, Dest, Due, DueChip, Enter, Field, Kept, Kind, Pasted, Save, Typed, cards_after,
};
use super::{Dismiss, FloatEvent, FloatSender, Message, PopupView};
use crate::capture;
use crate::clock::Clock;
use crate::editor::icons;
use crate::focus_page::{Verb, timer_controls};
use crate::key_sheet::{Way, tip_keys};
use crate::keys::{self, FocusNext};
use crate::platform::{self, Effect, Effects, Hwnd, Outline, PhysRect, RoundRect};
use crate::replay::{self, probe};
use crate::report::{BarSnapshot, FloatFace, FloatReport, ReadAt};
use crate::shell::{AppLibrary, stop_navigation};
use crate::tabs::{NewTab, NextTab};
use crate::text_field::{self, Edited, TextField};
use crate::theme::Theme;
use crate::ticker::{self, Face, FaceState, Ring, Ticker, state_key};

/// The window, in logical pixels: as wide as the widest bar, and as tall as
/// the tallest bar with the destination list under it. Multiples of 4, so
/// it is a whole number of physical pixels at 125%, 150%, and 175%.
pub const WINDOW_W: f32 = 720.;
pub const WINDOW_H: f32 = 432.;
/// The bar's top inside its window, room for it to rise in from.
const TOP: f32 = 8.;
/// The window's top below the work area's.
const BELOW_TOP: f32 = 40.;
/// One line of the field, and the space above and below the lines.
const LINE: f32 = 24.;
const PAD: f32 = 12.;
const MAX_ROWS: usize = 5;
const ANSWER_ROWS: usize = 4;
/// Between the bar and what opens under it.
const GAP: f32 = 8.;
const TYPE_ROW: f32 = 36.;
const TYPES_W: f32 = 300.;
const DEST_W: f32 = 248.;
const DEST_ROW: f32 = 32.;
/// The notes the destination list offers besides a new one.
const DEST_NOTES: usize = 5;
/// The most rows the tags list shows.
const TAG_ROWS: usize = 6;
const HINT_H: f32 = 24.;

/// The keys the bar's buttons name in their tooltips, which the bar reads
/// itself or takes from the main window's tabs.
const DEST_KEYS: &[Way] = &[Way::Keys(&["ctrl-o"])];
const TAG_KEYS: &[Way] = &[Way::Keys(&["ctrl-t"])];
const SWAP_KEYS: &[Way] = &[Way::Keys(&["ctrl-tab"])];

fn glyph(kind: Kind) -> icons::Glyph {
    match kind {
        Kind::Note => icons::menu::NOTE,
        Kind::Card => icons::menu::CARDS,
        Kind::Task => icons::menu::TASKS,
        Kind::Checklist => icons::menu::CHECKLIST,
        Kind::List => icons::menu::LIST,
        Kind::Code => icons::menu::CODE,
    }
}

fn type_probe(kind: Kind) -> &'static str {
    match kind {
        Kind::Note => "float-type-note",
        Kind::Card => "float-type-card",
        Kind::Task => "float-type-task",
        Kind::Checklist => "float-type-checklist",
        Kind::List => "float-type-list",
        Kind::Code => "float-type-code",
    }
}

fn physical(logical: f32, dpi: u32) -> i32 {
    (logical * dpi as f32 / 96.).round() as i32
}

/// Where the bar's window opens on a monitor at `dpi` with the work area
/// `work`: centred, a little below the top of the work area, so it is
/// below a taskbar at the top.
pub fn place(work: PhysRect, dpi: u32) -> PhysRect {
    let (w, h) = (physical(WINDOW_W, dpi), physical(WINDOW_H, dpi));
    PhysRect {
        x: work.x + (work.w - w) / 2,
        y: work.y + physical(BELOW_TOP, dpi),
        w: w.min(work.w),
        h,
    }
}

/// A rectangle in the window, in logical pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
}

impl Rect {
    fn round(self, scale: f32) -> RoundRect {
        let p = |v: f32| (v * scale).round() as i32;
        RoundRect {
            x: p(self.x),
            y: p(self.y),
            w: p(self.x + self.w) - p(self.x),
            h: p(self.y + self.h) - p(self.y),
            radius: p(self.radius),
        }
    }
}

/// The shape the bar's window has before its first frame: an empty bar
/// with the hint line under it when that still shows.
pub fn first_outline(dpi: u32, hints: bool) -> Outline {
    let scale = dpi as f32 / 96.;
    let bar = bar_rect(Kind::Note.width(false), 48.);
    let mut parts = vec![bar.round(scale)];
    if hints {
        parts.push(
            Rect {
                x: (WINDOW_W - 520.) / 2.,
                y: TOP + 48. + GAP,
                w: 520.,
                h: HINT_H,
                radius: HINT_H / 2.,
            }
            .round(scale),
        );
    }
    Outline::of(&parts)
}

fn bar_rect(width: f32, height: f32) -> Rect {
    Rect {
        x: ((WINDOW_W - width) / 2.).round(),
        y: TOP,
        w: width,
        h: height,
        radius: if height > 48. { 20. } else { 24. },
    }
}

impl Kind {
    /// The bar's width for this type.
    fn width(self, pasted_cards: bool) -> f32 {
        match self {
            Kind::Card => 720.,
            Kind::Code => 640.,
            Kind::Note if pasted_cards => 640.,
            _ => 560.,
        }
    }
}

/// Closes the bar the way given, at once: a capture is kept before the key
/// that asked for it has finished.
pub type Dismisser = Rc<dyn Fn(Dismiss, &mut App)>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Menu {
    None,
    /// The type list, opened by its chip. A `/` typed opens it too, which
    /// the text says, not this.
    Types,
    Dest,
    /// The tags the capture's note gets.
    Tags,
}

/// What the confirmation's **Open** opens.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Landed {
    Note(SpaceId),
    Tasks,
}

struct Confirm {
    head: SharedString,
    line: SharedString,
    landed: Landed,
}

/// Where a button's tooltip shows in the window, while one does.
type TipAt = Rc<Cell<Option<Rect>>>;

/// A button's tooltip. It reaches past the bar's edge, so it tells the bar
/// where it is, and the bar makes that part of the window's shape.
struct Tip {
    name: SharedString,
    ways: &'static [Way],
    at: TipAt,
    bar: WeakEntity<Bar>,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let keys = tip_keys(&cx.key_bindings().borrow(), self.ways);
        let (at, bar) = (self.at.clone(), self.bar.clone());
        crate::ui::tip(self.name.clone(), keys, &theme)
            .relative()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let shown = Some(Rect {
                            x: bounds.origin.x.into(),
                            y: bounds.origin.y.into(),
                            w: bounds.size.width.into(),
                            h: bounds.size.height.into(),
                            radius: crate::ui::R2,
                        });
                        if at.replace(shown) != shown {
                            // Not from inside this frame.
                            cx.defer(move |cx| {
                                let _ = bar.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
    }
}

pub struct Bar {
    library: Entity<AppLibrary>,
    events: FloatSender,
    dismiss: Dismisser,
    /// Shared with the controller, which reports it.
    view: Rc<Cell<PopupView>>,
    hwnd: Option<Hwnd>,
    kind: Kind,
    main: Entity<TextField>,
    question: Entity<TextField>,
    answer: Entity<TextField>,
    dest_field: Entity<TextField>,
    /// The tags list's filter, which a name not yet a tag makes one.
    tag_field: Entity<TextField>,
    /// The tags picked in this bar, which the note the capture lands in
    /// gets, with the `#word`s typed in it.
    tags: Vec<TagName>,
    /// The capture field that had the keys last, which gets them back from
    /// the timer, a list or a button.
    typing: Option<Field>,
    /// Where a button's tooltip shows.
    tip: TipAt,
    /// The root's keys, in the timer view and the confirmation.
    focus: FocusHandle,
    /// The timer's play or pause, which keeps the keys as its verb changes.
    primary: FocusHandle,
    menu: Menu,
    /// The highlighted row of the open list.
    menu_ix: usize,
    note_to: Dest,
    /// Whether `note_to` was picked in this bar, so a picked "New scratch
    /// note" differs from no pick.
    note_picked: bool,
    cards_to: Dest,
    /// Where this bar's cards go once the card note could not take one,
    /// which leaves `cards_to` as it was.
    fallback: Option<SpaceId>,
    due: DueChip,
    /// Cards saved since the bar opened.
    run: usize,
    /// The note those cards went to.
    run_to: Option<SpaceId>,
    confirm: Option<Confirm>,
    hints_seen: bool,
    /// Whether the window has been active. Losing the activation closes the
    /// bar only after it had it, so a bar that was never given the
    /// foreground stays open.
    was_active: bool,
    width: Tween,
    rise: Tween,
    /// Smoothly tweens the companion bar's Focus timer ring fill across state
    /// transitions and ticks.
    ring_part: Tween,
    /// Smoothly blends the timer ring's active accent presence (`0.0` paused,
    /// `1.0` running/up).
    ring_active: Tween,
    /// The region last sent, so an unchanged frame sends none.
    sent: Option<Outline>,
    /// Held while the capture fields hold text not kept yet, so a Windows
    /// session end waits until the app keeps it.
    held: Option<platform::HeldInput>,
}

impl Bar {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        library: Entity<AppLibrary>,
        ticker: Entity<Ticker>,
        events: FloatSender,
        dismiss: Dismisser,
        view: Rc<Cell<PopupView>>,
        first: PopupView,
        window: &mut Window,
        cx: &mut Context<Bar>,
    ) -> Bar {
        replay::register(replay::Target::Popup, window, cx);
        cx.on_release(|_, cx| replay::forget(replay::Target::Popup, cx))
            .detach();
        // Only the controller closes the bar, after it has kept the text.
        window.on_window_should_close(cx, |_, _| false);
        let field = |placeholder: &'static str, name: &'static str, rows: usize| {
            move |cx: &mut Context<TextField>| {
                TextField::new(placeholder, cx)
                    .named(name)
                    .multiline(rows)
                    .in_bar(15., LINE)
            }
        };
        let main = cx.new(field(Kind::Note.placeholder(), tx("Capture"), MAX_ROWS));
        let question = cx.new(|cx| {
            TextField::new(tx("Question"), cx)
                .named(tx("Front of the card"))
                .in_bar(15., LINE)
        });
        let answer = cx.new(field(tx("Answer"), tx("Back of the card"), ANSWER_ROWS));
        let dest_field = cx.new(|cx| {
            TextField::new(tx("Find a note"), cx)
                .named(tx("Find a note"))
                .in_bar(13., 20.)
        });
        let tag_field = cx.new(|cx| {
            TextField::new(tx("Find or add a tag"), cx)
                .named(tx("Find or add a tag"))
                .in_bar(13., 20.)
        });
        // The field's text as it is now, not the event's: keys typed in one
        // frame arrive before their events, and a type made from an older
        // text would drop what came after it.
        cx.subscribe_in(
            &main,
            window,
            |bar: &mut Bar, main, _: &Edited, window, cx| {
                let text = main.read(cx).text().to_owned();
                bar.main_edited(&text, window, cx)
            },
        )
        .detach();
        cx.subscribe(&question, |bar: &mut Bar, question, _: &Edited, cx| {
            // One line: a break that got in becomes a space.
            let now = question.read(cx).text().to_owned();
            if now.contains(['\n', '\r']) {
                let text = now.replace(['\n', '\r'], " ");
                question.update(cx, |field, cx| field.set_text(&text, cx));
            }
            bar.notify_shape(cx);
        })
        .detach();
        for field in [&answer, &dest_field, &tag_field] {
            cx.subscribe(field, |bar: &mut Bar, _, _: &Edited, cx| {
                bar.menu_ix = 0;
                bar.notify_shape(cx)
            })
            .detach();
        }
        cx.observe_window_activation(window, |bar, window, cx| {
            if window.is_window_active() {
                bar.was_active = true;
            } else if bar.was_active && bar.view.get() != PopupView::Confirm {
                (bar.dismiss)(Dismiss::Away, cx);
            }
        })
        .detach();
        // A button that had the keys gave way to another, so the view takes
        // them back and Esc still closes.
        cx.on_focus_lost(window, |bar: &mut Bar, window, cx| {
            bar.show(bar.view.get(), window, cx)
        })
        .detach();
        cx.observe(&ticker, |_, _, cx| cx.notify()).detach();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        let cards_to = prefs::cards_to(cx)
            .filter(|id| {
                library
                    .read(cx)
                    .quick_targets("")
                    .iter()
                    .any(|space| space.id() == *id)
            })
            .map_or(Dest::New, Dest::Note);
        let (init_part, init_active) = {
            let now_ts = Clock::now(cx);
            let lib = library.read(cx);
            let face = Face::of_library(lib, now_ts);
            let ring = ticker::ring(lib.timer(), now_ts);
            let up = matches!(face.state, FaceState::Waiting | FaceState::Finished);
            let paused = face.state == FaceState::Paused;
            let part = if up {
                1.
            } else if paused {
                0.
            } else {
                match ring {
                    Ring::Off => 0.,
                    Ring::Whole => 1.,
                    Ring::Part(part) => part,
                }
            };
            let active = if paused { 0. } else { 1. };
            (part, active)
        };
        let mut bar = Bar {
            library,
            events,
            dismiss,
            view,
            hwnd: platform::Hwnd::try_of(window),
            kind: Kind::Note,
            main,
            question,
            answer,
            dest_field,
            tag_field,
            tags: vec![],
            typing: None,
            tip: Rc::default(),
            focus: cx.focus_handle(),
            primary: cx.focus_handle().tab_stop(true),
            menu: Menu::None,
            menu_ix: 0,
            note_to: Dest::New,
            note_picked: false,
            cards_to,
            fallback: None,
            due: DueChip::new(Clock::today(cx)),
            run: 0,
            run_to: None,
            confirm: None,
            hints_seen: prefs::hints_seen(cx),
            was_active: false,
            width: Tween::still(Kind::Note.width(false)),
            rise: Tween::still(0.),
            ring_part: Tween::still(init_part),
            ring_active: Tween::still(init_active),
            sent: None,
            held: None,
        };
        bar.rise.retarget(1., glass::RISE, Instant::now());
        if let Dest::Note(id) = cards_to {
            bar.preload(id, cx);
        }
        bar.show(first, window, cx);
        bar
    }

    /// Switches to `view`. The capture view gives the keys back to the field
    /// that had them, whose caret is where it was, and the timer gives them
    /// to its play or pause button.
    pub fn show(&mut self, view: PopupView, window: &mut Window, cx: &mut Context<Bar>) {
        self.note_typing(window, cx);
        self.view.set(view);
        if view == PopupView::Timer {
            self.menu = Menu::None;
        }
        let focus = match view {
            PopupView::Capture => match (self.kind, self.menu) {
                (_, Menu::Dest) => self.dest_field.focus_handle(cx),
                (_, Menu::Tags) => self.tag_field.focus_handle(cx),
                (Kind::Card, _) => match self.typing {
                    Some(field) => self.field(field).focus_handle(cx),
                    None if self.question.read(cx).text().trim().is_empty() => {
                        self.question.focus_handle(cx)
                    }
                    None => self.answer.focus_handle(cx),
                },
                _ => self.main.focus_handle(cx),
            },
            PopupView::Timer => self.primary.clone(),
            PopupView::Confirm => self.focus.clone(),
        };
        window.focus(&focus, cx);
        cx.notify();
    }

    /// From the confirmation back to an empty capture, as the hotkey asks.
    pub fn reopen(&mut self, view: PopupView, window: &mut Window, cx: &mut Context<Bar>) {
        self.confirm = None;
        self.run = 0;
        self.run_to = None;
        self.fallback = None;
        self.due = DueChip::new(Clock::today(cx));
        self.was_active = false;
        self.show(view, window, cx);
    }

    /// Saves what the bar holds, in its type, where its chip says. With
    /// `confirm` the bar then shows the confirmation. False when it held
    /// nothing to keep, and while the confirmation already shows.
    pub fn finish(
        &mut self,
        confirm: bool,
        by: Save,
        window: &mut Window,
        cx: &mut Context<Bar>,
    ) -> bool {
        if self.view.get() == PopupView::Confirm {
            return false;
        }
        let kept = self.keep(by, cx);
        if kept && confirm {
            self.view.set(PopupView::Confirm);
            window.focus(&self.focus, cx);
        }
        cx.notify();
        kept
    }

    /// Saves what the bar holds for a close that shows nothing after it,
    /// such as quitting or opening the main window.
    pub fn finish_quietly(&mut self, cx: &mut Context<Bar>) -> bool {
        if self.view.get() == PopupView::Confirm {
            return false;
        }
        self.keep(Save::Close, cx)
    }

    /// `Esc`: what the bar holds is thrown away, and only the report hears
    /// of it. A card run's earlier cards are already in, so the bar still
    /// confirms them, and then it returns true.
    pub fn discard(&mut self, window: &mut Window, cx: &mut Context<Bar>) -> bool {
        if self.view.get() == PopupView::Confirm {
            return false;
        }
        let texts = match self.kind {
            Kind::Card => vec![self.text(Field::Question, cx), self.text(Field::Answer, cx)],
            _ => vec![self.text(Field::Main, cx)],
        };
        let blank = texts.iter().all(|text| text.trim().is_empty());
        let outcome = if blank { "blank" } else { "discarded" };
        FloatReport::capture(cx, outcome, &texts.join(" ?? "));
        self.confirm = self.run_saved(cx);
        self.empty(cx);
        let confirm = self.confirm.is_some();
        if confirm {
            self.view.set(PopupView::Confirm);
            window.focus(&self.focus, cx);
        }
        cx.notify();
        confirm
    }

    /// The confirmation for the cards a run already saved, if it saved any.
    fn run_saved(&self, cx: &App) -> Option<Confirm> {
        if self.run == 0 {
            return None;
        }
        let id = self.run_to.unwrap_or(match self.card_target() {
            Dest::Note(id) => id,
            Dest::New => SpaceId::INBOX,
        });
        let n = self.run;
        Some(Confirm {
            head: trn!("Saved {count} card", "Saved {count} cards", n).into(),
            line: self.name_of(id, cx).into(),
            landed: Landed::Note(id),
        })
    }

    fn notify_shape(&mut self, cx: &mut Context<Bar>) {
        cx.notify();
    }

    fn focused_field(&self, window: &Window, cx: &App) -> Option<Field> {
        if self.main.focus_handle(cx).is_focused(window) {
            Some(Field::Main)
        } else if self.question.focus_handle(cx).is_focused(window) {
            Some(Field::Question)
        } else if self.answer.focus_handle(cx).is_focused(window) {
            Some(Field::Answer)
        } else {
            None
        }
    }

    fn note_typing(&mut self, window: &Window, cx: &App) {
        if let Some(field) = self.focused_field(window, cx) {
            self.typing = Some(field);
        }
    }

    fn text(&self, field: Field, cx: &App) -> String {
        match field {
            Field::Main => self.main.read(cx).text().to_owned(),
            Field::Question => self.question.read(cx).text().to_owned(),
            Field::Answer => self.answer.read(cx).text().to_owned(),
        }
    }

    fn field(&self, field: Field) -> &Entity<TextField> {
        match field {
            Field::Main => &self.main,
            Field::Question => &self.question,
            Field::Answer => &self.answer,
        }
    }

    /// Pasted cards in a plain note, while it holds two or more, and the
    /// lines making them would leave out.
    fn pasted(&self, cx: &App) -> Option<Pasted> {
        (self.kind == Kind::Note)
            .then(|| quick::pasted(self.main.read(cx).text()))
            .flatten()
    }

    /// Where the next cards go: this bar's fallback once the note they
    /// were meant for could not take one, else a note picked in this bar
    /// before the text turned into cards, else the card note.
    fn card_target(&self) -> Dest {
        match (self.fallback, self.note_to) {
            (Some(id), _) => Dest::Note(id),
            (None, Dest::Note(_)) => self.note_to,
            (None, Dest::New) if self.note_picked => Dest::New,
            (None, Dest::New) => self.cards_to,
        }
    }

    /// The `/` menu's filter, while a `/` typed asks for it.
    fn slash(&self, cx: &App) -> Option<String> {
        (self.kind == Kind::Note && self.view.get() == PopupView::Capture)
            .then(|| quick::slash_query(self.main.read(cx).text()).map(str::to_owned))
            .flatten()
    }

    fn types_open(&self, cx: &App) -> bool {
        self.view.get() == PopupView::Capture
            && (self.menu == Menu::Types || self.slash(cx).is_some())
    }

    fn type_items(&self, cx: &App) -> Vec<Kind> {
        quick::menu_items(&self.slash(cx).unwrap_or_default())
    }

    fn main_edited(&mut self, text: &str, window: &mut Window, cx: &mut Context<Bar>) {
        self.menu_ix = self
            .menu_ix
            .min(self.type_items(cx).len().saturating_sub(1));
        if self.kind == Kind::Note {
            match quick::typed(text) {
                Typed::Stays => {}
                Typed::Becomes(kind, rest) => {
                    self.main.update(cx, |field, cx| field.set_text(&rest, cx));
                    self.set_kind_only(kind, cx);
                }
                Typed::Card(question, answer) => {
                    self.main.update(cx, |field, cx| field.set_text("", cx));
                    self.question
                        .update(cx, |field, cx| field.set_text(&question, cx));
                    self.answer
                        .update(cx, |field, cx| field.set_text(&answer, cx));
                    self.set_kind_only(Kind::Card, cx);
                    window.focus(&self.answer.focus_handle(cx), cx);
                }
                Typed::To(rest) => {
                    self.main.update(cx, |field, cx| field.set_text(&rest, cx));
                    self.menu = Menu::None;
                    self.open_dest(window, cx);
                }
            }
        }
        cx.notify();
    }

    fn set_kind_only(&mut self, kind: Kind, cx: &mut Context<Bar>) {
        self.kind = kind;
        self.typing = None;
        self.menu = Menu::None;
        self.menu_ix = 0;
        self.main.update(cx, |field, cx| {
            field.set_placeholder(kind.placeholder(), cx);
            field.set_mono(kind == Kind::Code, cx);
        });
    }

    /// A type picked from the list or its chip. What was typed stays,
    /// except the `/` that asked for the list.
    fn set_kind(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Bar>) {
        let typed = if self.slash(cx).is_some() {
            String::new()
        } else if self.kind == Kind::Card {
            let (q, a) = (self.text(Field::Question, cx), self.text(Field::Answer, cx));
            [q, a]
                .into_iter()
                .filter(|t| !t.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            self.text(Field::Main, cx)
        };
        if kind == Kind::Card {
            let (first, rest) = typed.split_once('\n').unwrap_or((&typed, ""));
            self.question
                .update(cx, |f, cx| f.set_text(first.trim(), cx));
            self.answer.update(cx, |f, cx| f.set_text(rest, cx));
            self.main.update(cx, |f, cx| f.set_text("", cx));
            self.set_kind_only(kind, cx);
            let to = if first.trim().is_empty() {
                &self.question
            } else {
                &self.answer
            };
            window.focus(&to.focus_handle(cx), cx);
        } else {
            self.question.update(cx, |f, cx| f.set_text("", cx));
            self.answer.update(cx, |f, cx| f.set_text("", cx));
            self.main.update(cx, |f, cx| f.set_text(&typed, cx));
            self.set_kind_only(kind, cx);
            window.focus(&self.main.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// Loads a note's document, so a capture sent there appends to it at
    /// once rather than going to a new note.
    fn preload(&self, id: SpaceId, cx: &mut Context<Bar>) {
        if self.library.read(cx).document(id).is_some() {
            return;
        }
        if let Some(writer) = cx
            .try_global::<crate::pdf::PdfWriter>()
            .map(|w| w.0.clone())
        {
            crate::loads::load(&writer, &self.library, id, cx).detach();
        }
    }

    fn dest(&self, cx: &App) -> Dest {
        if self.kind == Kind::Card || self.pasted(cx).is_some() {
            self.card_target()
        } else {
            self.note_to
        }
    }

    fn name_of(&self, id: SpaceId, cx: &App) -> String {
        self.library
            .read(cx)
            .space(id)
            .and_then(|space| space.title())
            .map_or_else(
                || tr("Untitled").to_owned(),
                |title| title.as_str().to_owned(),
            )
    }

    fn dest_label(&self, cx: &App) -> String {
        let cards = self.kind == Kind::Card || self.pasted(cx).is_some();
        match (self.dest(cx), cards) {
            (Dest::New, true) => tr("New card note").into(),
            (Dest::New, false) => tr("New scratch note").into(),
            (Dest::Note(id), _) => self.name_of(id, cx),
        }
    }

    /// The notes the destination list shows for what is typed in it.
    fn dest_notes(&self, cx: &App) -> Vec<(SpaceId, String)> {
        let query = self.dest_field.read(cx).text().to_owned();
        self.library
            .read(cx)
            .quick_targets(&query)
            .into_iter()
            .take(DEST_NOTES)
            .map(|space| {
                let name = space.title().map_or("", |t| t.as_str()).to_owned();
                (space.id(), name)
            })
            .collect()
    }

    fn pick_dest(&mut self, dest: Dest, window: &mut Window, cx: &mut Context<Bar>) {
        if self.kind == Kind::Card || self.pasted(cx).is_some() {
            self.cards_to = dest;
            self.fallback = None;
            if let Dest::Note(id) = dest {
                prefs::update(cx, |prefs| prefs.cards_to = Some(id));
            }
        }
        // The pick holds whatever the text turns into next.
        self.note_to = dest;
        self.note_picked = true;
        if let Dest::Note(id) = dest {
            self.preload(id, cx);
        }
        self.menu = Menu::None;
        self.show(PopupView::Capture, window, cx);
    }

    fn open_dest(&mut self, window: &mut Window, cx: &mut Context<Bar>) {
        if self.kind == Kind::Task {
            return;
        }
        if self.menu == Menu::Dest {
            self.menu = Menu::None;
        } else {
            self.menu = Menu::Dest;
            self.menu_ix = 0;
            self.dest_field.update(cx, |f, cx| f.set_text("", cx));
        }
        self.show(PopupView::Capture, window, cx);
    }

    fn open_types(&mut self, window: &mut Window, cx: &mut Context<Bar>) {
        self.menu = if self.menu == Menu::Types {
            Menu::None
        } else {
            Menu::Types
        };
        self.menu_ix = 0;
        self.show(PopupView::Capture, window, cx);
    }

    /// Whether what the bar holds now saves as a note that can take tags:
    /// not a task, and not cards, which go to a card note.
    fn taggable(&self, cx: &App) -> bool {
        !matches!(self.kind, Kind::Task | Kind::Card) && self.pasted(cx).is_none()
    }

    /// The tags the capture's note gets: those picked, then the `#word`s
    /// typed in a note, checklist or list, each once.
    fn all_tags(&self, cx: &App) -> Vec<TagName> {
        if !self.taggable(cx) {
            return vec![];
        }
        let mut tags = self.tags.clone();
        if self.kind != Kind::Code {
            let typed = quick::hashtags(self.main.read(cx).text());
            for name in typed.iter().filter_map(|t| TagName::parse(t).ok()) {
                if !tags.iter().any(|t| t.key() == name.key()) {
                    tags.push(name);
                }
            }
        }
        tags
    }

    /// The tags list's rows for what is typed in its field: the typed name
    /// when no tag has it yet, the picked tags, then every other tag whose
    /// name holds the text. True marks a row that makes a new tag.
    fn tag_rows(&self, cx: &App) -> Vec<(TagName, bool)> {
        let typed = self.tag_field.read(cx).text();
        let typed = typed.trim().trim_start_matches('#');
        let query = typed.to_lowercase();
        let holds = |name: &TagName| name.as_str().to_lowercase().contains(&query);
        let library = self.library.read(cx);
        let scratch = library.scratch_tag();
        let mut rows: Vec<(TagName, bool)> = vec![];
        if let Ok(name) = TagName::parse(typed) {
            let key = name.key();
            let known = library.tags().any(|t| t.key() == key);
            if !known && !self.tags.iter().any(|t| t.key() == key) {
                rows.push((name, true));
            }
        }
        rows.extend(
            self.tags
                .iter()
                .filter(|name| holds(name))
                .map(|name| (name.clone(), false)),
        );
        rows.extend(
            library
                .tags()
                .filter(|t| {
                    Some(t.id()) != scratch && !self.tags.iter().any(|p| p.key() == t.key())
                })
                .filter(|t| holds(t.name()))
                .map(|t| (t.name().clone(), false)),
        );
        rows.truncate(TAG_ROWS);
        rows
    }

    fn open_tags(&mut self, window: &mut Window, cx: &mut Context<Bar>) {
        if !self.taggable(cx) {
            return;
        }
        if self.menu == Menu::Tags {
            self.menu = Menu::None;
        } else {
            self.menu = Menu::Tags;
            self.menu_ix = 0;
            self.tag_field.update(cx, |f, cx| f.set_text("", cx));
        }
        self.show(PopupView::Capture, window, cx);
    }

    /// Picks the tag, or takes it off when picked. Picked with the keys, the
    /// list closes and the caret is back in the text. Picked with the mouse,
    /// it stays open for the next one, its field emptied.
    fn toggle_tag(
        &mut self,
        name: TagName,
        by_keys: bool,
        window: &mut Window,
        cx: &mut Context<Bar>,
    ) {
        let key = name.key();
        match self.tags.iter().position(|t| t.key() == key) {
            Some(ix) => {
                self.tags.remove(ix);
            }
            None => self.tags.push(name),
        }
        self.tag_field.update(cx, |f, cx| f.set_text("", cx));
        self.menu_ix = 0;
        if by_keys {
            self.menu = Menu::None;
        }
        self.show(PopupView::Capture, window, cx);
    }

    /// Puts the tags on the note a capture landed in. A tag is put on as the
    /// notes bar puts one, so a scratch note with a tag is filed.
    fn apply_tags(&self, id: SpaceId, tags: &[TagName], cx: &mut App) {
        if tags.is_empty() {
            return;
        }
        let now = Clock::now(cx);
        self.library.update(cx, |library, cx| {
            for name in tags {
                // A note that takes no tags, such as the Inbox, keeps none.
                let _ = library.tag_space(id, name, now);
            }
            cx.notify();
        });
    }

    /// Saves what the bar holds and empties it. True when something was
    /// kept, and then the confirmation says what and where.
    fn keep(&mut self, by: Save, cx: &mut Context<Bar>) -> bool {
        let main = self.text(Field::Main, cx);
        let (question, answer) = (self.text(Field::Question, cx), self.text(Field::Answer, cx));
        let tags = self.all_tags(cx);
        let confirm = match self.kind {
            Kind::Task => capture::keep_task(&main, self.due.day(), &self.library, cx).map(|_| {
                let line = match self.due.due {
                    Due::None => main.trim().to_owned(),
                    due => format!("{} \u{b7} {}", main.trim(), due.label()),
                };
                Confirm {
                    head: tr("Added to Tasks").into(),
                    line: line.into(),
                    landed: Landed::Tasks,
                }
            }),
            kind => {
                let quick = quick::quick_of(kind, &main, &question, &answer, by)
                    .expect("every type but a task is a Quick");
                let cards = matches!(quick, flumen_model::Quick::Cards(_));
                let to = if cards {
                    self.card_target()
                } else {
                    self.note_to
                };
                let count = capture::count(&quick);
                let kept = capture::keep(&quick, to.to(), &self.library, cx);
                if cards {
                    self.cards_kept(kept, cx);
                }
                match kept {
                    Some(kept) => {
                        let id = kept.id();
                        if !cards {
                            self.apply_tags(id, &tags, cx);
                        }
                        let named = to == Dest::Note(id);
                        let name = self.name_of(id, cx);
                        let (head, line) = match kind {
                            _ if cards => {
                                let n = self.run + count;
                                // The note the bar named couldn't take them:
                                // say so, and where they are.
                                let line = match (kept, to) {
                                    (Kept::Elsewhere(_), Dest::Note(meant)) => trf!(
                                        "In a new note, {name}, since {meant} couldn\u{2019}t take them",
                                        name = name,
                                        meant = self.name_of(meant, cx)
                                    ),
                                    _ => name,
                                };
                                (trn!("Saved {count} card", "Saved {count} cards", n), line)
                            }
                            Kind::Checklist | Kind::List => (
                                tr("Saved").into(),
                                match named {
                                    true => trn!(
                                        "{count} item in {place}",
                                        "{count} items in {place}",
                                        count,
                                        place = name
                                    ),
                                    false => trn!(
                                        "{count} item in a new scratch note",
                                        "{count} items in a new scratch note",
                                        count
                                    ),
                                },
                            ),
                            Kind::Code => (
                                tr("Saved").into(),
                                match named {
                                    true => trf!("Code in {place}", place = name),
                                    false => tr("Code in a new scratch note").into(),
                                },
                            ),
                            _ if named => {
                                (tr("Saved").into(), trf!("Added to {name}", name = name))
                            }
                            _ => (
                                tr("Saved").into(),
                                main.lines()
                                    .find(|l| !l.trim().is_empty())
                                    .unwrap_or("")
                                    .trim()
                                    .to_owned(),
                            ),
                        };
                        Some(Confirm {
                            head: head.into(),
                            line: line.into(),
                            landed: Landed::Note(id),
                        })
                    }
                    None => self.run_saved(cx),
                }
            }
        };
        let kept = confirm.is_some();
        self.confirm = confirm;
        self.empty(cx);
        if kept {
            self.hints_seen = true;
            prefs::update(cx, |prefs| prefs.hints_seen = true);
        }
        kept
    }

    /// Back to an empty plain note.
    fn empty(&mut self, cx: &mut Context<Bar>) {
        for field in [&self.main, &self.question, &self.answer] {
            field.update(cx, |f, cx| f.set_text("", cx));
        }
        self.set_kind_only(Kind::Note, cx);
        self.note_to = Dest::New;
        self.note_picked = false;
        self.tags.clear();
        self.tag_field.update(cx, |f, cx| f.set_text("", cx));
        self.due = DueChip::new(Clock::today(cx));
        // Kept or thrown away, the text is no longer held, even before
        // the bar draws again.
        self.held = None;
    }

    /// After cards were saved: the card note stays the one they went to
    /// when that is where the bar said, and a fallback is used for the
    /// rest of this bar without giving the card note up.
    fn cards_kept(&mut self, kept: Option<Kept>, cx: &mut Context<Bar>) {
        if let Some(Kept::At(id) | Kept::Elsewhere(id)) = kept {
            self.run_to = Some(id);
        }
        match kept {
            Some(Kept::At(id)) if self.fallback.is_none() => {
                self.cards_to = cards_after(self.cards_to, kept);
                prefs::update(cx, |prefs| prefs.cards_to = Some(id));
            }
            // They went to this bar's fallback note.
            Some(Kept::At(_)) | None => {}
            Some(Kept::Elsewhere(id)) => self.fallback = Some(id),
        }
    }

    /// Saves and closes, through the controller, which gives the
    /// foreground back. An empty bar just closes.
    fn save_and_close(&mut self, window: &mut Window, cx: &mut Context<Bar>) {
        let empty = [&self.main, &self.question, &self.answer]
            .iter()
            .all(|field| field.read(cx).text().trim().is_empty());
        // An empty bar closes as Esc closes it, which keeps nothing once.
        if !empty && self.finish(true, Save::Enter, window, cx) {
            (self.dismiss)(Dismiss::Saved, cx);
        } else {
            (self.dismiss)(Dismiss::Escape, cx);
        }
    }

    /// `Enter` on a card's answer: the card goes in now, and the next
    /// starts.
    fn save_card(&mut self, window: &mut Window, cx: &mut Context<Bar>) {
        let (question, answer) = (self.text(Field::Question, cx), self.text(Field::Answer, cx));
        let quick = flumen_model::Quick::Cards(vec![(question, answer)]);
        let kept = capture::keep(&quick, self.card_target().to(), &self.library, cx);
        self.cards_kept(kept, cx);
        if kept.is_some() {
            self.run += 1;
            prefs::update(cx, |prefs| prefs.hints_seen = true);
            self.hints_seen = true;
        }
        self.question.update(cx, |f, cx| f.set_text("", cx));
        self.answer.update(cx, |f, cx| f.set_text("", cx));
        window.focus(&self.question.focus_handle(cx), cx);
        cx.notify();
    }

    fn enter(
        &mut self,
        key: Enter,
        field: Field,
        window: &mut Window,
        cx: &mut Context<Bar>,
    ) -> bool {
        let text = self.text(field, cx);
        let question = self.text(Field::Question, cx);
        match quick::on_enter(self.kind, field, &text, &question, key) {
            Act::Save => self.save_and_close(window, cx),
            Act::SaveWithoutLastLine => {
                let trimmed = text.trim_end().to_owned();
                self.main.update(cx, |f, cx| f.set_text(&trimmed, cx));
                self.save_and_close(window, cx);
            }
            Act::NewLine if key == Enter::Shift => return false,
            Act::NewLine => self
                .field(field)
                .update(cx, |f, cx| f.insert("\n", window, cx)),
            Act::ToAnswer => window.focus(&self.answer.focus_handle(cx), cx),
            Act::ToQuestion => window.focus(&self.question.focus_handle(cx), cx),
            Act::SaveCard => self.save_card(window, cx),
            Act::Nothing => {}
        }
        true
    }

    fn move_menu(&mut self, down: bool, cx: &mut Context<Bar>) {
        let len = match self.menu {
            Menu::Dest => 1 + self.dest_notes(cx).len(),
            Menu::Tags => self.tag_rows(cx).len(),
            _ => self.type_items(cx).len(),
        };
        if len == 0 {
            return;
        }
        self.menu_ix = if down {
            (self.menu_ix + 1) % len
        } else {
            (self.menu_ix + len - 1) % len
        };
        cx.notify();
    }

    fn pick_highlighted(&mut self, window: &mut Window, cx: &mut Context<Bar>) {
        if self.menu == Menu::Tags {
            // Enter on an empty field is done picking.
            if self.tag_field.read(cx).text().trim().is_empty() {
                return self.close_menu(window, cx);
            }
            if let Some((name, _)) = self.tag_rows(cx).into_iter().nth(self.menu_ix) {
                self.toggle_tag(name, true, window, cx);
            }
        } else if self.menu == Menu::Dest {
            let dest = match self.menu_ix {
                0 => Dest::New,
                n => match self.dest_notes(cx).get(n - 1) {
                    Some((id, _)) => Dest::Note(*id),
                    None => return,
                },
            };
            self.pick_dest(dest, window, cx);
        } else if let Some(kind) = self.type_items(cx).get(self.menu_ix).copied() {
            self.set_kind(kind, window, cx);
        }
    }

    fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Bar>) {
        if self.slash(cx).is_some() {
            self.main.update(cx, |f, cx| f.set_text("", cx));
        }
        self.menu = Menu::None;
        self.show(PopupView::Capture, window, cx);
    }

    fn on_submit(&mut self, _: &text_field::Submit, window: &mut Window, cx: &mut Context<Bar>) {
        cx.stop_propagation();
        if self.list_open() || self.types_open(cx) {
            return self.pick_highlighted(window, cx);
        }
        if let Some(field) = self.focused_field(window, cx) {
            self.enter(Enter::Plain, field, window, cx);
        }
    }

    fn on_new_line(&mut self, _: &text_field::NewLine, window: &mut Window, cx: &mut Context<Bar>) {
        let Some(field) = self.focused_field(window, cx) else {
            return;
        };
        if self.enter(Enter::Shift, field, window, cx) {
            cx.stop_propagation();
        }
    }

    fn on_done(&mut self, _: &text_field::Done, window: &mut Window, cx: &mut Context<Bar>) {
        cx.stop_propagation();
        if self.list_open() || self.types_open(cx) {
            return self.close_menu(window, cx);
        }
        (self.dismiss)(Dismiss::Escape, cx);
    }

    fn on_backspace(
        &mut self,
        _: &text_field::Backspace,
        window: &mut Window,
        cx: &mut Context<Bar>,
    ) {
        let Some(field) = self.focused_field(window, cx) else {
            return;
        };
        let empty = |f: Field| self.text(f, cx).is_empty();
        let back = match (self.kind, field) {
            (Kind::Note, _) => false,
            (Kind::Card, Field::Question) => empty(Field::Question) && empty(Field::Answer),
            (Kind::Card, _) => false,
            (_, _) => empty(Field::Main),
        };
        if back {
            cx.stop_propagation();
            self.set_kind_only(Kind::Note, cx);
            window.focus(&self.main.focus_handle(cx), cx);
            cx.notify();
        }
    }

    /// Whether a list with its own field shows: where the capture goes, or
    /// its tags.
    fn list_open(&self) -> bool {
        matches!(self.menu, Menu::Dest | Menu::Tags)
    }

    fn on_vertical(&mut self, down: bool, cx: &mut Context<Bar>) {
        if self.list_open() || self.types_open(cx) {
            cx.stop_propagation();
            self.move_menu(down, cx);
        }
    }

    /// `Tab` picks the highlighted type while the types show and indents
    /// code. Anywhere else it walks on: from the text to the buttons after
    /// it, and around.
    fn on_tab(&mut self, _: &FocusNext, window: &mut Window, cx: &mut Context<Bar>) {
        if self.view.get() != PopupView::Capture || self.list_open() {
            return;
        }
        if self.types_open(cx) {
            cx.stop_propagation();
            self.pick_highlighted(window, cx);
        } else if self.kind == Kind::Code && self.focused_field(window, cx).is_some() {
            cx.stop_propagation();
            self.main.update(cx, |f, cx| f.insert("    ", window, cx));
        }
    }

    /// `Ctrl+Tab`, the main window's next tab, swaps the text and the timer
    /// here.
    fn on_swap(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Bar>) {
        cx.stop_propagation();
        match self.view.get() {
            PopupView::Capture => self.show(PopupView::Timer, window, cx),
            PopupView::Timer => self.show(PopupView::Capture, window, cx),
            PopupView::Confirm => {}
        }
    }

    /// A button's `.tooltip(..)`: its name, then its keys.
    fn tip(
        &self,
        name: &'static str,
        ways: &'static [Way],
        cx: &mut Context<Bar>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + use<> {
        let (at, bar) = (self.tip.clone(), cx.weak_entity());
        move |_, cx| {
            let (at, bar) = (at.clone(), bar.clone());
            cx.new(|cx| {
                cx.on_release(|tip: &mut Tip, cx| {
                    tip.at.set(None);
                    let _ = tip.bar.update(cx, |_, cx| cx.notify());
                })
                .detach();
                Tip {
                    name: name.into(),
                    ways,
                    at,
                    bar,
                }
            })
            .into()
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Bar>) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let field = self.focused_field(window, cx);
        match key {
            "escape"
                if field.is_none()
                    && !self.dest_field.focus_handle(cx).is_focused(window)
                    && !self.tag_field.focus_handle(cx).is_focused(window) =>
            {
                cx.stop_propagation();
                if self.menu != Menu::None {
                    self.close_menu(window, cx);
                } else {
                    (self.dismiss)(Dismiss::Escape, cx);
                }
            }
            "enter" if mods.control && self.view.get() == PopupView::Capture => {
                cx.stop_propagation();
                match field {
                    Some(field) => {
                        self.enter(Enter::Ctrl, field, window, cx);
                    }
                    None => self.save_and_close(window, cx),
                }
            }
            // Where the capture goes, from the keyboard.
            "o" if mods.control
                && !mods.shift
                && !mods.alt
                && self.view.get() == PopupView::Capture
                && self.kind != Kind::Task =>
            {
                cx.stop_propagation();
                self.open_dest(window, cx);
            }
            "up" | "down"
                if self.list_open() || (self.types_open(cx) && field != Some(Field::Main)) =>
            {
                cx.stop_propagation();
                self.move_menu(key == "down", cx);
            }
            _ => {}
        }
    }

    /// The bar's height for what it holds now.
    fn height(&self, cx: &App) -> f32 {
        if self.view.get() != PopupView::Capture {
            return 48.;
        }
        let rows = match self.kind {
            Kind::Card => self.answer.read(cx).rows_shown().clamp(1, ANSWER_ROWS),
            _ => self.main.read(cx).rows_shown().clamp(1, MAX_ROWS),
        };
        2. * PAD + LINE * rows as f32
    }

    fn target_width(&self, cx: &App) -> f32 {
        match self.view.get() {
            PopupView::Confirm => 400.,
            PopupView::Timer => 560.,
            PopupView::Capture => self.kind.width(self.pasted(cx).is_some()),
        }
    }

    fn hints(&self, cx: &App) -> Vec<String> {
        let mut hints: Vec<String> = match (self.kind, self.pasted(cx)) {
            (Kind::Note, Some(p)) if p.left_out > 0 => vec![
                trn!(
                    "\u{21b5} make {count} card in {note}, leaving out {lines}",
                    "\u{21b5} make {count} cards in {note}, leaving out {lines}",
                    p.cards.len(),
                    note = self.dest_label(cx),
                    lines = trn!("{count} line", "{count} lines", p.left_out)
                ),
                tr("a click away keeps all of it as a note").into(),
                tr("Esc discard").into(),
            ],
            (Kind::Note, Some(p)) => vec![
                trn!(
                    "\u{21b5} make {count} card in {note}",
                    "\u{21b5} make {count} cards in {note}",
                    p.cards.len(),
                    note = self.dest_label(cx)
                ),
                tr("one card per line: question ?? answer").into(),
                tr("Esc discard").into(),
            ],
            (Kind::Note, None) => vec![
                match self.note_to {
                    Dest::New => tr("\u{21b5} save as a scratch note").into(),
                    Dest::Note(id) => trf!("\u{21b5} add to {note}", note = self.name_of(id, cx)),
                },
                tr("Ctrl+O or /to choose the note").into(),
                tr("Shift+\u{21b5} new line").into(),
                tr("Ctrl+Tab timer").into(),
                tr("Esc discard").into(),
            ],
            (Kind::Card, _) => vec![
                tr("\u{21b5} question \u{2192} answer").into(),
                tr("\u{21b5} on the answer saves, and the next card starts").into(),
                tr("Esc done, dropping the card being typed").into(),
            ],
            (Kind::Task, _) => vec![
                tr("\u{21b5} add to Tasks").into(),
                tr("click the date to change it").into(),
                tr("Esc discard").into(),
            ],
            (Kind::Checklist | Kind::List, _) => vec![
                tr("\u{21b5} new item").into(),
                tr("\u{21b5} on an empty item saves").into(),
                tr("Ctrl+\u{21b5} save").into(),
                tr("Backspace on empty: plain note").into(),
            ],
            (Kind::Code, _) => vec![
                tr("\u{21b5} new line").into(),
                tr("Ctrl+\u{21b5} save").into(),
                tr("Esc discard").into(),
            ],
        };
        if self.kind == Kind::Note && self.pasted(cx).is_none() && self.hints_seen {
            hints.clear();
        }
        hints
    }

    fn render_capture(&mut self, g: &Glass, theme: &Theme, cx: &mut Context<Bar>) -> AnyElement {
        let kind = self.kind;
        let pasted = self.pasted(cx);
        let left = div()
            .h(px(46.))
            .flex()
            .flex_none()
            .items_center()
            .map(|slot| {
                if kind == Kind::Note {
                    slot.child(
                        Mark {
                            size: 22.,
                            part: 0.,
                            track: g.track,
                            ring: g.hue(),
                            wave: g.hue(),
                            stem: g.text,
                            dashed: false,
                            glyph: 14.,
                            rim_inset: 1.4,
                            rim_width: 1.6,
                        }
                        .element(),
                    )
                } else {
                    slot.child(
                        keys::tab_stop(
                            div().id("float-kind"),
                            Role::Button,
                            trf!("Type: {kind}. Change it", kind = kind.label()),
                            theme,
                        )
                        .relative()
                        .h(px(28.))
                        .px(px(8.))
                        .gap(px(4.))
                        .flex()
                        .items_center()
                        .rounded(px(14.))
                        .bg(g.accent_soft)
                        .text_color(g.accent)
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .whitespace_nowrap()
                        .child(probe("float-kind", 0))
                        .child(
                            div()
                                .flex()
                                .child(crate::ui::glyph(glyph(kind), crate::ui::ICON_SM)),
                        )
                        .child(kind.chip())
                        .cursor_pointer()
                        .on_click(cx.listener(|bar, _, window, cx| bar.open_types(window, cx))),
                    )
                }
            });
        let gutter = matches!(kind, Kind::Checklist | Kind::List).then(|| {
            let lines = self
                .main
                .read(cx)
                .text()
                .split('\n')
                .count()
                .clamp(1, MAX_ROWS);
            div()
                .flex()
                .flex_col()
                .flex_none()
                .py(px(PAD))
                .children((0..lines).map(|_| {
                    let mark = if kind == Kind::Checklist {
                        div()
                            .size(px(12.))
                            .rounded(px(3.))
                            .border_1()
                            .border_color(g.faint)
                    } else {
                        div().size(px(4.)).rounded(px(2.)).bg(g.muted)
                    };
                    div()
                        .h(px(LINE))
                        .w(px(16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(mark)
                }))
        });
        let fields = if kind == Kind::Card {
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .gap(px(8.))
                .items_start()
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .py(px(PAD))
                        .child(self.question.clone())
                        .child(probe("float-question", 0)),
                )
                .child(
                    div()
                        .h(px(46.))
                        .flex()
                        .flex_none()
                        .items_center()
                        .child(key_cap("??", g)),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .py(px(PAD))
                        .child(self.answer.clone())
                        .child(probe("float-answer", 0)),
                )
        } else {
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .py(px(PAD))
                .child(self.main.clone())
                .child(probe("float-field", 0))
        };
        let face = Face::of_library(self.library.read(cx), Clock::now(cx));
        let mut right = div()
            .h(px(46.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.));
        if kind == Kind::Task {
            let due = self.due.due;
            right = right.child(
                chip(
                    "float-due",
                    trf!("Due {date}. Change it", date = due.in_sentence()),
                    theme,
                    g,
                )
                .text_color(if due == Due::None { g.muted } else { g.text })
                .child(probe("float-due", 0))
                .child(
                    div()
                        .flex()
                        .child(crate::ui::glyph(icons::menu::CALENDAR, crate::ui::ICON_SM)),
                )
                .child(due.label())
                .cursor_pointer()
                .on_click(cx.listener(|bar, _, window, cx| {
                    bar.due.pick(Clock::today(cx));
                    // The keys go back to the field, so Enter still saves.
                    bar.show(PopupView::Capture, window, cx)
                })),
            );
        }
        if let Some(p) = &pasted {
            right = right.child(
                div()
                    .relative()
                    .h(px(28.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .rounded(px(14.))
                    .bg(g.accent_soft)
                    .text_color(g.accent)
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .whitespace_nowrap()
                    .child(probe("float-cards", 0))
                    .child(p.label()),
            );
        }
        // Always shown, so where a capture goes can be picked before typing.
        {
            let label = if kind == Kind::Task {
                tr("Tasks").to_owned()
            } else {
                self.dest_label(cx)
            };
            let count = (kind == Kind::Card).then(|| match self.card_target() {
                Dest::Note(id) => self.library.read(cx).card_count(id).unwrap_or(self.run),
                Dest::New => self.run,
            });
            let count = count.filter(|n| *n > 0 && self.card_target() != Dest::New);
            let task = kind == Kind::Task;
            let mut dest = chip(
                "float-dest",
                trf!("Where it goes: {label}", label = label),
                theme,
                g,
            )
            .text_color(g.muted)
            .max_w(px(220.))
            .child(probe("float-dest", 0))
            .child(
                div()
                    .flex()
                    .child(crate::ui::glyph(icons::menu::ARROW_RIGHT, 12.)),
            )
            .when_some(count, |chip, n| {
                chip.child(
                    div()
                        .text_color(g.text)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(trn!("{count} in", "{count} in", n)),
                )
            })
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(label),
            );
            if !task {
                let name = if kind == Kind::Card || pasted.is_some() {
                    tr("Add cards to")
                } else {
                    tr("Save to")
                };
                dest = dest
                    .aria_expanded(self.menu == Menu::Dest)
                    .tooltip(self.tip(name, DEST_KEYS, cx))
                    .cursor_pointer()
                    .on_click(cx.listener(|bar, _, window, cx| bar.open_dest(window, cx)));
            }
            right = right.child(dest);
        }
        if self.taggable(cx) {
            let tags = self.all_tags(cx);
            let label = match tags.as_slice() {
                [] => tr("Tag").to_owned(),
                [one] => format!("#{}", one.as_str()),
                [one, rest @ ..] => format!("#{} +{}", one.as_str(), rest.len()),
            };
            let named = tags
                .iter()
                .map(|t| t.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let aria = if tags.is_empty() {
                tr("Add a tag (Ctrl+T)").to_owned()
            } else {
                trf!("Tags: {named}. Change them (Ctrl+T)", named = named)
            };
            right = right.child(
                chip("float-tags", aria, theme, g)
                    .text_color(if tags.is_empty() { g.muted } else { g.text })
                    .max_w(px(150.))
                    .child(probe("float-tags", 0))
                    .child(
                        div()
                            .flex()
                            .child(crate::ui::glyph(icons::menu::TAG, crate::ui::ICON_SM)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(label),
                    )
                    .aria_expanded(self.menu == Menu::Tags)
                    .tooltip(self.tip(tr("Tags"), TAG_KEYS, cx))
                    .cursor_pointer()
                    .on_click(cx.listener(|bar, _, window, cx| bar.open_tags(window, cx))),
            );
        }
        if kind == Kind::Note && pasted.is_none() {
            let running = face.state == FaceState::Running;
            let up = matches!(face.state, FaceState::Waiting | FaceState::Finished);
            let active = face.state != FaceState::Idle;
            right = right.child(key_cap("\u{21b5}", g)).child(
                chip(
                    "float-time",
                    trf!("Timer {time}", time = face.time()),
                    theme,
                    g,
                )
                .h(px(32.))
                .rounded(px(16.))
                .text_color(if active { g.text } else { g.muted })
                .child(probe("float-time", 0))
                .when(running, |chip| {
                    chip.child(div().size(px(4.)).rounded(px(2.)).bg(g.accent))
                })
                .child(if up {
                    tr("Time’s up").to_owned()
                } else {
                    face.time()
                })
                .tooltip(self.tip(tr("Focus timer"), SWAP_KEYS, cx))
                .cursor_pointer()
                .on_click(cx.listener(|bar, _, window, cx| bar.show(PopupView::Timer, window, cx))),
            );
        }
        right = right.child(self.round_button(
            "float-open",
            tr("Open Flumen"),
            &[],
            icons::OPEN,
            g,
            theme,
            cx,
            |bar, _, _| bar.events.send(FloatEvent::OpenMain),
        ));
        div()
            .flex()
            .size_full()
            .items_start()
            .gap(px(8.))
            .child(left)
            .children(gutter)
            .child(fields)
            .child(right)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn round_button(
        &self,
        id: &'static str,
        label: &'static str,
        ways: &'static [Way],
        glyph: icons::Glyph,
        g: &Glass,
        theme: &Theme,
        cx: &mut Context<Bar>,
        run: impl Fn(&mut Bar, &mut Window, &mut Context<Bar>) + 'static,
    ) -> impl IntoElement {
        let (hover, text) = (g.hover, g.text);
        keys::tab_stop(div().id(id), Role::Button, label, theme)
            .relative()
            .flex_none()
            .size(px(32.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(g.muted)
            .hover(move |s| s.bg(hover).text_color(text))
            .tooltip(self.tip(label, ways, cx))
            .child(probe(id, 0))
            .child(crate::ui::glyph(glyph, crate::ui::ICON))
            .cursor_pointer()
            .on_click(cx.listener(move |bar, _, window, cx| run(bar, window, cx)))
    }

    fn render_timer(
        &mut self,
        g: &Glass,
        theme: &Theme,
        width: f32,
        now_inst: Instant,
        cx: &mut Context<Bar>,
    ) -> AnyElement {
        let now = Clock::now(cx);
        let library = self.library.read(cx);
        let face = Face::of_library(library, now);
        let ring = ticker::ring(library.timer(), now);
        let part = match ring {
            Ring::Off => 0.,
            Ring::Whole => 1.,
            Ring::Part(part) => part,
        };
        let picks = library.timer().picks();
        let task = ticker::task_titles(library, picks.tasks().iter().copied());
        let note = picks.spaces().iter().find_map(|id| {
            library
                .space(*id)
                .and_then(|s| s.title())
                .map(|t| t.as_str().to_owned())
        });
        let line = match (task, note) {
            (Some(t), Some(n)) => format!("{t} \u{b7} {n}"),
            (Some(t), None) => t,
            (None, Some(n)) => n,
            (None, None) => String::new(),
        };
        FloatReport::observe_face(
            cx,
            FloatFace {
                place: "popup",
                state: state_key(face.state),
                shown: face.time(),
                ring: Ring::Off,
                read: ReadAt(now),
            },
        );
        let up = matches!(face.state, FaceState::Waiting | FaceState::Finished);
        let phase = match (face.state, face.phase) {
            (FaceState::Paused, _) => tr("Paused"),
            (FaceState::Finished, _) | (FaceState::Waiting, _) => trc("state", "Done"),
            (_, Some(Phase::ShortBreak | Phase::LongBreak)) => tr("Break"),
            _ => tr("Focus"),
        };
        let controls = timer_controls(&face);
        // The first control is play or pause, Start break, or End session
        // once a countdown has run out; End session also has a button of
        // its own while another verb comes first.
        let primary = controls.first().copied();
        let stop = controls.iter().skip(1).any(|c| c.verb == Verb::Stop);
        let mut buttons = div()
            .h(px(46.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.));
        if let Some(control) = primary {
            let verb = control.verb;
            let id = match verb {
                Verb::Start => "float-start",
                Verb::Pause => "float-pause",
                Verb::Resume => "float-resume",
                Verb::StartNext => "float-next",
                Verb::Stop | Verb::Reset => "float-stop",
            };
            let button = div()
                .id(id)
                .track_focus(&self.primary)
                .role(Role::Button)
                .aria_label(control.label)
                .relative()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(probe(id, 0))
                .cursor_pointer()
                .on_click(cx.listener(move |bar, _, _, cx| verb.run(&bar.library, cx)));
            let accent = g.accent;
            let button = button.focus_visible(move |s| {
                s.shadow(vec![gpui::BoxShadow {
                    color: accent,
                    offset: gpui::point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(2.),
                    inset: true,
                }])
            });
            buttons = buttons.child(if verb == Verb::StartNext {
                button
                    .h(px(32.))
                    .px(px(16.))
                    .rounded(px(16.))
                    .border_1()
                    .border_color(g.accent)
                    .text_color(g.accent)
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .whitespace_nowrap()
                    .child(control.label)
            } else {
                button
                    .size(px(32.))
                    .rounded_full()
                    .bg(g.accent)
                    .text_color(g.on_accent)
                    .child(crate::ui::glyph(
                        match verb {
                            Verb::Pause => icons::PAUSE,
                            Verb::Stop => icons::STOP,
                            Verb::Reset => icons::RESTART,
                            _ => icons::PLAY,
                        },
                        crate::ui::ICON,
                    ))
            });
        }
        if stop {
            buttons = buttons.child(self.round_button(
                "float-stop",
                tr("End session"),
                &[],
                icons::STOP,
                g,
                theme,
                cx,
                |bar, _, cx| Verb::Stop.run(&bar.library, cx),
            ));
        }
        buttons = buttons
            .child(self.round_button(
                "float-back",
                tr("Back to capture"),
                SWAP_KEYS,
                icons::menu::PEN,
                g,
                theme,
                cx,
                |bar, window, cx| bar.show(PopupView::Capture, window, cx),
            ))
            .child(self.round_button(
                "float-open",
                tr("Open Flumen"),
                &[],
                icons::OPEN,
                g,
                theme,
                cx,
                |bar, _, _| bar.events.send(FloatEvent::OpenMain),
            ));
        let active = matches!(face.state, FaceState::Running | FaceState::Paused);
        let paused = face.state == FaceState::Paused;
        let breaks = matches!(face.phase, Some(Phase::ShortBreak | Phase::LongBreak));
        let target_part = if up {
            1.
        } else if paused {
            0.
        } else {
            part
        };
        let target_active = if paused { 0. } else { 1. };
        self.ring_part
            .retarget(target_part, crate::motion::TIMER_STATE, now_inst);
        self.ring_active
            .retarget(target_active, crate::motion::TIMER_STATE, now_inst);
        let shown_part = self.ring_part.value(now_inst).clamp(0., 1.);
        let shown_active = self.ring_active.value(now_inst).clamp(0., 1.);
        let hue = super::glass::Hue {
            live: shown_active,
            calm: breaks.then_some(g.calm),
            ..g.hue()
        };
        div()
            .relative()
            .flex()
            .size_full()
            .items_start()
            .gap(px(12.))
            .child(
                div()
                    .h(px(46.))
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        Mark {
                            size: 26.,
                            part: shown_part,
                            track: g.track,
                            ring: hue,
                            wave: hue,
                            stem: crate::motion::lerp_hsla(g.faint, g.text, shown_active),
                            dashed: paused,
                            glyph: 16.,
                            rim_inset: 1.5,
                            rim_width: 1.8,
                        }
                        .element(),
                    )
                    .child(div().text_size(px(13.)).text_color(g.muted).child(phase))
                    .child(
                        div()
                            .relative()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if up { g.accent } else { g.text })
                            .child(probe("float-timer-time", 0))
                            .child(if up { "0:00".to_owned() } else { face.time() }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(13.))
                            .text_color(g.muted)
                            .child(line),
                    ),
            )
            .child(buttons)
            .when(active, |view| {
                view.child(
                    div()
                        .absolute()
                        .left(px(-12.))
                        .bottom(px(-1.))
                        .h(px(2.))
                        .w(px((width * shown_part).max(0.)))
                        .bg(g.accent),
                )
            })
            .into_any_element()
    }

    fn render_confirm(&mut self, g: &Glass, theme: &Theme, cx: &mut Context<Bar>) -> AnyElement {
        let (head, line) = self
            .confirm
            .as_ref()
            .map(|c| (c.head.clone(), c.line.clone()))
            .unwrap_or_default();
        let hover = g.hover;
        // Read out whole: what was saved, and where to.
        crate::ui::says(div().id("float-saved"), format!("{head} {line}"))
            .h(px(46.))
            .flex()
            .size_full()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .size(px(20.))
                    .flex_none()
                    .rounded_full()
                    .bg(g.accent)
                    .text_color(g.on_accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::ui::glyph(icons::menu::CHECK, 12.)),
            )
            .child(
                div()
                    .relative()
                    .flex_none()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .whitespace_nowrap()
                    .child(probe("float-saved", 0))
                    .child(head),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(13.))
                    .text_color(g.muted)
                    .child(line),
            )
            .child(
                keys::tab_stop(
                    div().id("float-confirm-open"),
                    Role::Button,
                    tr("Open"),
                    theme,
                )
                .relative()
                .flex_none()
                .h(px(28.))
                .px(px(12.))
                .flex()
                .items_center()
                .rounded(px(14.))
                .text_size(px(13.))
                .text_color(g.accent)
                .hover(move |s| s.bg(hover))
                .child(probe("float-confirm-open", 0))
                .child(tr("Open"))
                .cursor_pointer()
                .on_click(cx.listener(|bar, _, _, cx| bar.open_landed(cx))),
            )
            .into_any_element()
    }

    /// The confirmation's **Open**: the note it saved to, or **Tasks**, in
    /// the main window.
    fn open_landed(&mut self, cx: &mut Context<Bar>) {
        let Some(landed) = self.confirm.as_ref().map(|c| c.landed) else {
            return;
        };
        let now = Clock::now(cx);
        self.library.update(cx, |library, cx| {
            match landed {
                Landed::Note(id) => library.open_space(id, now),
                Landed::Tasks => library.navigate(Page::Tasks),
            }
            cx.notify();
        });
        self.events.send(FloatEvent::OpenMain);
    }

    fn render_types(
        &mut self,
        at: Rect,
        g: &Glass,
        theme: &Theme,
        cx: &mut Context<Bar>,
    ) -> AnyElement {
        let items = self.type_items(cx);
        let ix = self.menu_ix.min(items.len().saturating_sub(1));
        let rows: Vec<AnyElement> = items
            .iter()
            .enumerate()
            .map(|(n, &kind)| {
                let on = n == ix;
                let hover = g.hover;
                let id = type_probe(kind);
                keys::tab_stop(div().id(id), Role::MenuItem, kind.label(), theme)
                    .relative()
                    .h(px(TYPE_ROW))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(8.))
                    .when(on, |row| row.bg(g.selected))
                    .hover(move |s| s.bg(hover))
                    .child(probe(id, 0))
                    .child(
                        div()
                            .flex()
                            .text_color(if on { g.accent } else { g.faint })
                            .child(crate::ui::glyph(glyph(kind), crate::ui::ICON_LG)),
                    )
                    .child(div().flex_1().text_size(px(14.)).child(kind.label()))
                    .child(
                        div()
                            .font_family(platform::MONO_FONT)
                            .text_size(px(12.))
                            .text_color(g.faint)
                            .child(kind.shortcut()),
                    )
                    .cursor_pointer()
                    .on_click(cx.listener(move |bar, _, window, cx| bar.set_kind(kind, window, cx)))
                    .into_any_element()
            })
            .collect();
        glass_box(at, 16., g)
            .id("float-types")
            .role(Role::Menu)
            .aria_label(tr("Capture types"))
            .p(px(4.))
            .flex()
            .flex_col()
            .text_color(g.text)
            .when(rows.is_empty(), |menu| {
                menu.child(
                    div()
                        .h(px(TYPE_ROW))
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .text_size(px(13.))
                        .text_color(g.faint)
                        .child(tr("No type matches.")),
                )
            })
            .children(rows)
            .into_any_element()
    }

    fn render_dest(
        &mut self,
        at: Rect,
        g: &Glass,
        theme: &Theme,
        cx: &mut Context<Bar>,
    ) -> AnyElement {
        let cards = self.kind == Kind::Card || self.pasted(cx).is_some();
        let current = self.dest(cx);
        let notes = self.dest_notes(cx);
        let ix = self.menu_ix.min(notes.len());
        let hover = g.hover;
        let row = |n: usize,
                   id: &'static str,
                   label: String,
                   glyph: icons::Glyph,
                   on: bool,
                   theme: &Theme| {
            keys::tab_stop(div().id((id, n)), Role::MenuItem, label.clone(), theme)
                .relative()
                .h(px(DEST_ROW))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(8.))
                .when(n == ix, |row| row.bg(g.selected))
                .hover(move |s| s.bg(hover))
                .child(probe(id, if n == 0 { 0 } else { n - 1 }))
                .child(
                    div()
                        .flex()
                        .text_color(g.faint)
                        .child(crate::ui::glyph(glyph, crate::ui::ICON_SM)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(13.))
                        .child(label),
                )
                .when(on, |row| {
                    row.child(
                        div()
                            .flex()
                            .text_color(g.accent)
                            .child(crate::ui::glyph(icons::menu::CHECK, crate::ui::ICON_SM)),
                    )
                })
        };
        let new_label = if cards {
            tr("New card note")
        } else {
            tr("New scratch note")
        };
        let mut menu = glass_box(at, 16., g)
            .id("float-dest-list")
            .role(Role::Menu)
            .aria_label(if cards {
                tr("Add cards to")
            } else {
                tr("Save to")
            })
            .p(px(4.))
            .flex()
            .flex_col()
            .text_color(g.text)
            .child(
                div()
                    .h(px(28.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .text_size(px(12.))
                    .text_color(g.faint)
                    .child(if cards {
                        tr("Add cards to")
                    } else {
                        tr("Save to")
                    }),
            )
            .child(
                div()
                    .relative()
                    .h(px(32.))
                    .mx(px(4.))
                    .mb(px(4.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .rounded(px(8.))
                    .bg(g.key)
                    .child(self.dest_field.clone())
                    .child(probe("float-dest-field", 0)),
            )
            .child(
                row(
                    0,
                    "float-dest-new",
                    new_label.into(),
                    icons::menu::PLUS,
                    current == Dest::New,
                    theme,
                )
                .cursor_pointer()
                .on_click(cx.listener(|bar, _, window, cx| bar.pick_dest(Dest::New, window, cx))),
            );
        for (n, (id, name)) in notes.into_iter().enumerate() {
            menu =
                menu.child(
                    row(
                        n + 1,
                        "float-dest-note",
                        name,
                        icons::menu::NOTE,
                        current == Dest::Note(id),
                        theme,
                    )
                    .cursor_pointer()
                    .on_click(cx.listener(move |bar, _, window, cx| {
                        bar.pick_dest(Dest::Note(id), window, cx)
                    })),
                );
        }
        menu.into_any_element()
    }

    /// The tags list: a field that filters the tags and names a new one,
    /// and a row for each, ticked while picked.
    fn render_tags(
        &mut self,
        at: Rect,
        g: &Glass,
        theme: &Theme,
        cx: &mut Context<Bar>,
    ) -> AnyElement {
        let rows = self.tag_rows(cx);
        let ix = self.menu_ix.min(rows.len().saturating_sub(1));
        let hover = g.hover;
        let mut menu = glass_box(at, 16., g)
            .id("float-tag-list")
            .role(Role::Menu)
            .aria_label(tr("Tags"))
            .p(px(4.))
            .flex()
            .flex_col()
            .text_color(g.text)
            .child(
                div()
                    .h(px(28.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .text_size(px(12.))
                    .text_color(g.faint)
                    .child(tr("Tags")),
            )
            .child(
                div()
                    .relative()
                    .h(px(32.))
                    .mx(px(4.))
                    .mb(px(4.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .rounded(px(8.))
                    .bg(g.key)
                    .child(self.tag_field.clone())
                    .child(probe("float-tag-field", 0)),
            );
        if rows.is_empty() {
            menu = menu.child(
                div()
                    .h(px(DEST_ROW))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .text_size(px(13.))
                    .text_color(g.faint)
                    .child(tr("Type a name to make a tag")),
            );
        }
        let mut have = 0;
        for (n, (name, new)) in rows.into_iter().enumerate() {
            let picked = self.tags.iter().any(|t| t.key() == name.key());
            let (id, nth) = if new {
                ("float-tag-new", 0)
            } else {
                have += 1;
                ("float-tag", have - 1)
            };
            let label = if new {
                trf!("Create tag \u{201c}{name}\u{201d}", name = name.as_str())
            } else {
                name.as_str().to_owned()
            };
            let aria = match (new, picked) {
                (true, _) => label.clone(),
                (false, true) => trf!("{label}, picked. Take it off", label = label),
                (false, false) => label.clone(),
            };
            menu = menu.child(
                keys::tab_stop(div().id((id, n)), Role::MenuItem, aria, theme)
                    .relative()
                    .h(px(DEST_ROW))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(8.))
                    .when(n == ix, |row| row.bg(g.selected))
                    .hover(move |s| s.bg(hover))
                    .child(probe(id, nth))
                    .child(div().flex().text_color(g.faint).child(crate::ui::glyph(
                        if new {
                            icons::menu::PLUS
                        } else {
                            icons::menu::TAG
                        },
                        crate::ui::ICON_SM,
                    )))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(13.))
                            .child(label),
                    )
                    .when(picked, |row| {
                        row.child(
                            div()
                                .flex()
                                .text_color(g.accent)
                                .child(crate::ui::glyph(icons::menu::CHECK, crate::ui::ICON_SM)),
                        )
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(
                        move |bar, event: &gpui::ClickEvent, window, cx| {
                            bar.toggle_tag(name.clone(), event.is_keyboard(), window, cx)
                        },
                    )),
            );
        }
        menu.into_any_element()
    }

    /// The bar, and what shows under it, where this frame draws them.
    fn layout(&self, now: Instant, hints_w: f32, cx: &App) -> (Rect, Option<Rect>) {
        let width = self.width.value(now);
        let height = self.height(cx);
        let rise = self.rise.value(now);
        let mut bar = bar_rect(width, height);
        bar.y -= (1. - rise) * 8.;
        let under_y = bar.y + height + GAP;
        let below = if self.view.get() != PopupView::Capture {
            None
        } else if self.menu == Menu::Dest {
            let notes = self.dest_notes(cx).len();
            Some(Rect {
                x: bar.x + bar.w - DEST_W - 8.,
                y: under_y,
                w: DEST_W,
                h: 8. + 28. + 36. + DEST_ROW * (1 + notes) as f32,
                radius: 16.,
            })
        } else if self.menu == Menu::Tags {
            let rows = self.tag_rows(cx).len().max(1);
            Some(Rect {
                x: bar.x + bar.w - DEST_W - 8.,
                y: under_y,
                w: DEST_W,
                h: 8. + 28. + 36. + DEST_ROW * rows as f32,
                radius: 16.,
            })
        } else if self.types_open(cx) {
            let n = self.type_items(cx).len().max(1);
            Some(Rect {
                x: bar.x,
                y: under_y,
                w: TYPES_W,
                h: 8. + TYPE_ROW * n as f32,
                radius: 16.,
            })
        } else if hints_w > 0. {
            Some(Rect {
                x: ((WINDOW_W - hints_w) / 2.).round(),
                y: under_y,
                w: hints_w,
                h: HINT_H,
                radius: HINT_H / 2.,
            })
        } else {
            None
        };
        (bar, below)
    }

    /// Sends the window its region when this frame's differs from the last
    /// one sent. It reaches Windows through the controller's task, never
    /// from inside this frame.
    fn send_shape(&mut self, outline: Outline) {
        if self.sent == Some(outline) {
            return;
        }
        let Some(hwnd) = self.hwnd else {
            return;
        };
        self.sent = Some(outline);
        let mut effects = Effects::default();
        effects.push(Effect::Shape { hwnd, outline });
        let _ = self.events.0.try_send(Message::Apply(effects));
    }
}

fn text_width(window: &Window, text: &str, size: f32) -> f32 {
    let font = window.text_style().font();
    let run = TextRun {
        len: text.len(),
        font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    f32::from(
        window
            .text_system()
            .shape_line(text.to_owned().into(), px(size), &[run], None)
            .width,
    )
}

fn key_cap(text: &'static str, g: &Glass) -> impl IntoElement {
    div()
        .flex_none()
        .px(px(6.))
        .rounded(px(4.))
        .bg(g.key)
        .text_size(px(12.))
        .line_height(px(20.))
        .text_color(g.faint)
        .font_family(platform::UI_FONT)
        .child(text)
}

fn chip(id: &'static str, label: String, theme: &Theme, g: &Glass) -> gpui::Stateful<gpui::Div> {
    let hover = g.hover;
    keys::tab_stop(div().id(id), Role::Button, label, theme)
        .relative()
        .flex_none()
        .h(px(28.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(4.))
        .rounded(px(14.))
        .text_size(px(13.))
        .whitespace_nowrap()
        .hover(move |s| s.bg(hover))
}

fn glass_box(at: Rect, radius: f32, g: &Glass) -> gpui::Div {
    div()
        .absolute()
        .left(px(at.x))
        .top(px(at.y))
        .w(px(at.w))
        .h(px(at.h))
        .rounded(px(radius))
        .bg(g.fill)
        .border_1()
        .border_color(g.edge)
        .overflow_hidden()
}

impl Focusable for Bar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Bar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let g = Glass::of(&theme);
        let now = Instant::now();
        let view = self.view.get();
        self.note_typing(window, cx);
        // Every edit of a capture field draws the bar again, so this follows
        // what the fields hold.
        let holds = view != PopupView::Confirm
            && [Field::Main, Field::Question, Field::Answer]
                .iter()
                .any(|field| !self.text(*field, cx).trim().is_empty());
        if holds != self.held.is_some() {
            self.held = holds.then(platform::HeldInput::new);
        }
        self.width
            .retarget(self.target_width(cx), glass::RESIZE, now);
        let mut hints =
            if view == PopupView::Capture && self.menu == Menu::None && !self.types_open(cx) {
                self.hints(cx)
            } else {
                vec![]
            };
        let pill_w = |hints: &[String]| {
            let text: f32 = hints.iter().map(|h| text_width(window, h, 12.)).sum();
            (text + 12. * hints.len().saturating_sub(1) as f32 + 24. + 2.).div_euclid(4.) * 4. + 4.
        };
        // The hints come most useful first. In a longer language the line
        // can outgrow the window, which would cut both its ends: the last
        // hints go until it fits.
        while hints.len() > 1 && pill_w(&hints) > WINDOW_W - 16. {
            hints.pop();
        }
        let hints_w = if hints.is_empty() { 0. } else { pill_w(&hints) };
        let (bar, below) = self.layout(now, hints_w, cx);
        let scale = window.scale_factor();
        let mut parts = vec![bar.round(scale)];
        if let Some(below) = below {
            parts.push(below.round(scale));
        }
        if let Some(tip) = self.tip.get() {
            parts.push(tip.round(scale));
        }
        let outline = Outline::of(&parts);
        self.send_shape(outline);
        if cx.has_global::<FloatReport>() {
            let lo = |f: fn(&RoundRect) -> i32| parts.iter().map(f).min().unwrap_or(0);
            let hi = |f: fn(&RoundRect) -> i32| parts.iter().map(f).max().unwrap_or(0);
            let (x0, y0) = (lo(|p| p.x), lo(|p| p.y));
            let (x1, y1) = (hi(|p| p.x + p.w), hi(|p| p.y + p.h));
            let chip = match (self.kind, self.pasted(cx)) {
                (Kind::Task, _) => self.due.due.key().to_owned(),
                (Kind::Note, Some(p)) => p.label(),
                (Kind::Card, _) => match self.card_target() {
                    Dest::Note(id) => trn!(
                        "{count} in",
                        "{count} in",
                        self.library.read(cx).card_count(id).unwrap_or(self.run)
                    ),
                    Dest::New => "-".into(),
                },
                // A note's tags, picked or typed.
                _ => match self.all_tags(cx) {
                    tags if tags.is_empty() => "-".into(),
                    tags => tags
                        .iter()
                        .map(|t| format!("#{}", t.as_str()))
                        .collect::<Vec<_>>()
                        .join(" "),
                },
            };
            let snapshot = BarSnapshot {
                view: match view {
                    PopupView::Capture => "capture",
                    PopupView::Timer => "timer",
                    PopupView::Confirm => "confirm",
                },
                kind: self.kind.key(),
                width: self.width.target() as u32,
                height: self.height(cx) as u32,
                hints: !hints.is_empty(),
                menu: match self.menu {
                    Menu::Dest => "dest",
                    Menu::Tags => "tags",
                    _ if self.types_open(cx) => "types",
                    _ => "none",
                },
                dest: if view == PopupView::Capture && self.kind != Kind::Task {
                    self.dest_label(cx)
                } else if self.kind == Kind::Task {
                    tr("Tasks").into()
                } else {
                    "-".into()
                },
                chip,
                shape: (x0, y0, x1 - x0, y1 - y0),
            };
            FloatReport::observe_bar(cx, snapshot);
        }
        let body = match view {
            PopupView::Capture => self.render_capture(&g, &theme, cx),
            PopupView::Timer => self.render_timer(&g, &theme, bar.w, now, cx),
            PopupView::Confirm => self.render_confirm(&g, &theme, cx),
        };
        let timer_moving = view == PopupView::Timer
            && (self.ring_part.moving(now) || self.ring_active.moving(now));
        if glass::animates() && (self.width.moving(now) || self.rise.moving(now) || timer_moving) {
            window.request_animation_frame();
        }
        let below_el = below.map(|at| {
            if self.menu == Menu::Dest {
                self.render_dest(at, &g, &theme, cx)
            } else if self.menu == Menu::Tags {
                self.render_tags(at, &g, &theme, cx)
            } else if self.types_open(cx) {
                self.render_types(at, &g, &theme, cx)
            } else {
                glass_box(at, HINT_H / 2., &g)
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .px(px(12.))
                    .text_size(px(12.))
                    .text_color(g.faint)
                    .whitespace_nowrap()
                    .child(probe("float-hint", 0))
                    .children(hints.into_iter().map(|h| div().child(h)))
                    .into_any_element()
            }
        });
        let opacity = self.rise.value(now);
        let in_capture = view == PopupView::Capture;
        keys::walk(stop_navigation(div()))
            .map(crate::ui::root_font)
            .id("float-popup")
            .role(Role::Dialog)
            .aria_label(tr("Flumen companion"))
            .when(!in_capture, |root| {
                root.track_focus(&self.focus)
                    .capture_any_mouse_down(cx.listener(|bar, _, window, cx| {
                        // A press beside the buttons leaves the keys with the
                        // view, so Esc still closes.
                        if !bar.primary.is_focused(window) {
                            window.focus(&bar.focus, cx);
                        }
                    }))
            })
            .capture_action(cx.listener(Self::on_submit))
            .capture_action(cx.listener(Self::on_new_line))
            .capture_action(cx.listener(Self::on_done))
            .capture_action(cx.listener(Self::on_backspace))
            .capture_action(
                cx.listener(|bar: &mut Bar, _: &text_field::Up, _, cx| bar.on_vertical(false, cx)),
            )
            .capture_action(
                cx.listener(|bar: &mut Bar, _: &text_field::Down, _, cx| bar.on_vertical(true, cx)),
            )
            .capture_action(cx.listener(Self::on_tab))
            .capture_action(cx.listener(Self::on_swap))
            // Ctrl+T, a new tab in the main window, is the capture's tags
            // here.
            .capture_action(
                cx.listener(|bar: &mut Bar, _: &NewTab, window, cx| {
                    if bar.view.get() == PopupView::Capture && bar.taggable(cx) {
                        cx.stop_propagation();
                        bar.open_tags(window, cx);
                    }
                }),
            )
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .relative()
            .text_color(g.text)
            .text_size(px(15.))
            .opacity(opacity)
            .child(replay::frame_start())
            .child(
                div()
                    .absolute()
                    .left(px(bar.x))
                    .top(px(bar.y))
                    .w(px(bar.w))
                    .h(px(bar.h))
                    .rounded(px(bar.radius))
                    .bg(g.fill)
                    .border_1()
                    .border_color(g.edge)
                    .overflow_hidden()
                    .pl(px(12.))
                    .pr(px(8.))
                    .child(body),
            )
            .children(below_el)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> PhysRect {
        PhysRect { x, y, w, h }
    }

    #[test]
    fn the_bar_opens_at_the_top_centre_of_the_work_area_at_every_scale() {
        // The primary at 100% with a taskbar at the bottom, a 125% display
        // with one at the top, and 150%.
        let cases = [
            (rect(0, 0, 1920, 1032), 96, rect(600, 40, 720, 432)),
            (rect(-1920, 48, 1920, 1032), 120, rect(-1410, 98, 900, 540)),
            (rect(0, 0, 2560, 1392), 144, rect(740, 60, 1080, 648)),
        ];
        for (work, dpi, want) in cases {
            let at = place(work, dpi);
            assert_eq!(at, want, "dpi {dpi}");
            assert!(work.contains(at), "inside the work area at dpi {dpi}");
        }
    }

    #[test]
    fn a_tooltip_names_keys_the_bar_takes() {
        let mut keymap = gpui::Keymap::default();
        crate::keys::bind_all(&mut keymap);
        let named = |ways| tip_keys(&keymap, ways).map(|keys| keys.to_string());
        assert_eq!(named(DEST_KEYS).as_deref(), Some("Ctrl+O"));
        // The two the bar takes from the main window's tabs are bound there.
        let bound = |action| crate::key_sheet::way_text(&keymap, Way::Bound(action, &["Window"]));
        let tag = named(TAG_KEYS).expect("the tag button names its keys");
        assert_eq!(tag, "Ctrl+T");
        assert_eq!(bound(|| Box::new(NewTab)), Some(tag));
        let swap = named(SWAP_KEYS).expect("the timer button names its keys");
        assert_eq!(swap, "Ctrl+Tab");
        assert!(bound(|| Box::new(NextTab)).is_some_and(|keys| keys.contains(&swap)));
    }

    #[test]
    fn every_size_of_the_bar_is_a_multiple_of_4() {
        for kind in Kind::ALL {
            for pasted in [false, true] {
                assert_eq!(kind.width(pasted) % 4., 0., "{kind:?}");
            }
        }
        for rows in 1..=MAX_ROWS {
            assert_eq!((2. * PAD + LINE * rows as f32) % 4., 0.);
        }
        for size in [
            WINDOW_W, WINDOW_H, TOP, BELOW_TOP, GAP, TYPE_ROW, TYPES_W, DEST_W, DEST_ROW, HINT_H,
            400., 48.,
        ] {
            assert_eq!(size % 4., 0., "{size}");
        }
        assert_eq!(bar_rect(560., 48.).x % 4., 0.);
    }

    #[test]
    fn the_first_outline_is_the_empty_bar_and_its_hints() {
        let outline = first_outline(96, true);
        assert_eq!(
            outline.parts()[0],
            RoundRect {
                x: 80,
                y: 8,
                w: 560,
                h: 48,
                radius: 24
            }
        );
        assert_eq!(outline.parts().len(), 2);
        assert_eq!(first_outline(120, false).parts()[0].w, 700);
    }
}
