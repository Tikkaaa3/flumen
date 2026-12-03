//! Vim's keys, read into commands and run on a note page through a
//! `Host`, so every change goes through Flumen's own edits and undo. The
//! editor is one host, and the tests drive another over a `Library`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use flumen_model::{
    BlockId, BlockKind, DeleteBy, Document, Edit, Fragment, InsertBy, MarkSet, Point, Rev,
    Selection, TableOp,
};
use unicode_segmentation::UnicodeSegmentation;

use super::ex::{self, Addr, Ex};
use super::flat::{Class, Flat};
use super::motions::*;
use crate::editor::motion::Dir;

mod commands;
use commands::*;

/// A key Vim reads. Every other key, and every key with `Ctrl` but these,
/// stays the app's.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Char(char),
    Esc,
    Enter,
    Backspace,
    Delete,
    CtrlR,
    /// Half a screen down and up.
    CtrlD,
    CtrlU,
    /// A screen down and up.
    CtrlF,
    CtrlB,
    /// Visual block in Normal; the app's paste in Insert.
    CtrlV,
    /// The word before the caret in Insert; the app's close-tab elsewhere.
    CtrlW,
    /// The arrows: `h` `j` `k` `l` in Normal and Visual, the app's moves in
    /// Insert. Macros record them.
    Left,
    Right,
    Up,
    Down,
    /// The app's `Tab` and `Shift+Tab` in every mode: a table's next cell
    /// or the one before, a list line's level. Macros record them.
    Tab,
    ShiftTab,
}

/// The most keys one `@` plays, macros inside it too, so a macro that
/// calls itself can't hang the app.
const MOST_PLAYED: usize = 100_000;

/// How deep `@` inside a macro goes.
const MOST_DEPTH: usize = 20;

/// How many bytes a note's text may grow by while `@` plays, so a macro
/// or `@:` that doubles the text stops before memory runs out. A note
/// already longer than this may grow to twice its length.
#[cfg(not(test))]
const MOST_TEXT: usize = 10 * 1024 * 1024;
/// Small in tests, so a test can reach it quickly.
#[cfg(test)]
const MOST_TEXT: usize = 4 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Normal,
    Insert,
    /// `R`: typing writes over the characters.
    Replace,
    Visual {
        line: bool,
    },
}

impl Mode {
    /// What the note's foot shows.
    pub fn label(self) -> &'static str {
        match self {
            Mode::Normal => "NORMAL",
            Mode::Insert => "INSERT",
            Mode::Replace => "REPLACE",
            Mode::Visual { line: false } => "VISUAL",
            Mode::Visual { line: true } => "VISUAL LINE",
        }
    }
}

/// What Vim needs from the page it runs on.
pub trait Host {
    fn doc(&self) -> &Document;
    /// The blocks the caret moves in: the page's, after a hidden title.
    fn blocks(&self) -> Range<usize>;
    fn selection(&self) -> Option<Selection>;
    /// `keep_column` keeps the column `j` and `k` aim for.
    fn set_selection(&mut self, selection: Selection, keep_column: bool);
    /// Applies an edit at the selection as Flumen's undo records it, and
    /// takes the selection it leaves. False when it was refused.
    fn edit(&mut self, edit: Edit) -> bool;
    /// Undo and redo. `held` steps inside the hold `@` keeps open and
    /// keeps it: `u` inside a macro takes back only the macro's own last
    /// change. False when there was nothing to step.
    fn undo(&mut self, held: bool) -> bool;
    fn redo(&mut self, held: bool) -> bool;
    /// Moves the caret up to `count` rows on screen, keeping its column,
    /// and says how many it moved. On the first or last row it stays put:
    /// it never jumps to the row's edge as the app's Up and Down do.
    fn rows(&mut self, dir: Dir, count: usize) -> usize;
    /// From now until `release`, the edits are one undo step.
    fn hold(&mut self);
    fn release(&mut self);
    fn copy(&mut self, text: String);
    fn clipboard(&mut self) -> Option<String>;
    /// Does what the app does with a key Vim left to it, as a macro plays
    /// one: Insert's typing, `Enter`, `Backspace`, `Delete`, and paste.
    fn pass(&mut self, key: Key);
    /// Where the screen's top and bottom rows are, for `H`, `M`, and `L`.
    fn screen(&mut self) -> Option<(Point, Point)>;
    /// Moves the view and the caret a screen, or half of one, as
    /// `PageDown` does.
    fn page(&mut self, dir: Dir, half: bool);
    /// `:q`: closes the note's tab.
    fn close(&mut self);
    /// The app's Down on the last row of a last table, code block, card,
    /// or image: a new line after it, with the caret there. False,
    /// changing nothing, anywhere else.
    fn spare_line(&mut self) -> bool;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Case {
    Lower,
    Upper,
    Toggle,
}

impl Case {
    fn letter(self) -> char {
        match self {
            Case::Lower => 'u',
            Case::Upper => 'U',
            Case::Toggle => '~',
        }
    }

    fn apply(self, text: &str) -> String {
        match self {
            Case::Lower => text.to_lowercase(),
            Case::Upper => text.to_uppercase(),
            Case::Toggle => text
                .chars()
                .flat_map(|c| match c.is_lowercase() {
                    true => c.to_uppercase().collect::<Vec<_>>(),
                    false => c.to_lowercase().collect::<Vec<_>>(),
                })
                .collect(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    Delete,
    Change,
    Yank,
    /// `>` and `<`.
    Indent {
        out: bool,
    },
    /// `gu`, `gU`, and `g~`.
    Case(Case),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FindKind {
    /// `f`
    To,
    /// `t`
    Till,
    /// `F`
    Back,
    /// `T`
    BackTill,
}

impl FindKind {
    fn reversed(self) -> FindKind {
        match self {
            FindKind::To => FindKind::Back,
            FindKind::Till => FindKind::BackTill,
            FindKind::Back => FindKind::To,
            FindKind::BackTill => FindKind::Till,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Find {
    pub kind: FindKind,
    pub ch: char,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    /// `+` and `Enter`.
    NextLine,
    /// `-`
    PrevLine,
    /// `_`
    ThisLine,
    Word {
        big: bool,
    },
    Back {
        big: bool,
    },
    End {
        big: bool,
    },
    /// `ge` and `gE`.
    EndBack {
        big: bool,
    },
    LineStart,
    FirstBlankFree,
    LineEnd,
    /// `g_`
    LastBlankFree,
    FirstLine,
    LastLine,
    ParaBack,
    ParaNext,
    /// `%`
    Match,
    Find(Find),
    Again {
        reverse: bool,
    },
    /// `n` and `N`, and the end of `/` and `?`.
    Search {
        reverse: bool,
    },
    /// `*` and `#`.
    Star {
        back: bool,
    },
    /// `H`, `M`, and `L`: lines on the screen.
    Screen(Screen),
    /// `` `a `` to the mark itself, and `'a` to its line.
    Mark {
        name: char,
        line: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Top,
    Middle,
    Bottom,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ObjectKind {
    Word { big: bool },
    Quote(char),
    Bracket(u8, u8),
    Para,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Object {
    pub kind: ObjectKind,
    pub around: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Motion(Motion),
    /// `dd`, `cc`, `yy`, `>>`, `gUU`.
    Lines,
    Object(Object),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Entry {
    Before,
    After,
    LineStart,
    LineEnd,
    Below,
    Above,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    Move(Motion),
    Operate(Op, Target),
    Insert(Entry),
    /// `x`
    Remove,
    /// `s`
    Substitute,
    /// `R`
    ReplaceMode,
    Put {
        before: bool,
    },
    /// `J`, and `gJ` without spaces.
    Join {
        spaces: bool,
    },
    Replace(char),
    /// `~`
    Case,
    Undo,
    Redo,
    Repeat,
    Visual {
        line: bool,
    },
    /// `gv`
    Reselect,
    /// An operator on Visual's selection.
    OnSelection(Op),
    /// An operator on the whole lines of Visual's selection: `S`, `D`,
    /// `Y`.
    OnLines(Op),
    /// Visual's `J` and `gJ`.
    JoinSelection {
        spaces: bool,
    },
    /// Visual's `r`.
    ReplaceSelection(char),
    /// Visual's `p` and `P`.
    PutOver {
        before: bool,
    },
    /// Visual's `o`.
    Swap,
    /// Visual's `iw` and the rest.
    Select(Object),
    /// `Ctrl+V`
    Block,
    /// Visual block's `I` and `A`: typing that goes on every line.
    BlockInsert {
        after: bool,
    },
    /// `Ctrl+D`, `Ctrl+U`, `Ctrl+F`, and `Ctrl+B`.
    Scroll {
        dir: Dir,
        half: bool,
    },
    /// `m{a-z}`
    SetMark(char),
    /// `q{register}`
    Record(char),
    /// `q` while recording.
    StopRecord,
    /// `@{register}`; `@@` plays the last one again.
    Play(char),
    /// `:` and its line, which `Vim::ex_line` holds.
    Ex,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Command {
    pub cmd: Cmd,
    pub count: Option<usize>,
    /// `"x` before the command.
    pub register: Option<char>,
}

impl Command {
    fn times(&self) -> usize {
        self.count.unwrap_or(1)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Wait {
    G,
    Find(FindKind),
    Replace,
    Object {
        around: bool,
    },
    /// After `"`.
    Register,
    /// After `m`.
    Mark,
    /// After `` ` `` or `'`.
    Jump {
        line: bool,
    },
    /// After `q`.
    Record,
    /// After `@`.
    Play,
}

#[derive(Clone, Default, Debug)]
struct Pending {
    count: Option<usize>,
    op: Option<Op>,
    /// The count typed before the operator.
    op_count: Option<usize>,
    wait: Option<Wait>,
    register: Option<char>,
    /// `/` or `?` and what is typed after it, before `Enter`.
    search: Option<(bool, String)>,
    /// What is typed after `:`, before `Enter`.
    ex: Option<String>,
    /// The keys so far, which the foot shows.
    typed: String,
}

enum Fed {
    More,
    Done(Command),
    /// Read and dropped, as Vim drops a key that makes no command.
    Dropped,
    /// Not Vim's: the app does what the key does.
    Pass,
}

/// How much of the page a Visual change took, which `.` takes again from
/// the cursor.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Size {
    Chars(usize),
    Lines(usize),
}

/// The last change, which `.` makes again.
#[derive(Clone, Debug)]
struct Change {
    command: Command,
    /// What was typed after it, for a change that ends in Insert.
    text: Option<String>,
    visual: Option<Size>,
}

/// Insert or Replace since a command entered it.
#[derive(Clone, Debug)]
struct Typing {
    start: Point,
    command: Command,
    visual: Option<Size>,
    /// Visual block's `I`, `A`, and `c`: the typing goes on these lines
    /// too.
    block: Option<BlockTyping>,
}

/// The other lines of a Visual block that take what `I`, `A`, or `c`
/// typed on its first.
#[derive(Clone, Debug)]
struct BlockTyping {
    /// The lines by their number from the page's first, after the first.
    lines: Vec<usize>,
    /// The column, in characters, the typing goes in at.
    col: usize,
    /// `A` past a short line's end fills it with spaces; `I` and `c` leave
    /// a line that doesn't reach the column alone.
    pad: bool,
    /// `$A`: at each line's end.
    at_end: bool,
}

/// A region an operator acts on, in the flat text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Region {
    Chars(usize, usize),
    /// The starts of the first and last lines.
    Lines(usize, usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum How {
    Exclusive,
    Inclusive,
    Lines,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Reach {
    pub at: usize,
    pub how: How,
}

/// What was last yanked or deleted here, which a put reads when the
/// clipboard still holds its text.
#[derive(Clone, Debug)]
struct Yank {
    text: String,
    lines: bool,
    fragment: Option<Fragment>,
    /// A Visual block's: each line of `text` goes on a line of its own, at
    /// one column.
    block: bool,
}

impl Yank {
    fn plain(text: String, lines: bool) -> Yank {
        Yank {
            text,
            lines,
            fragment: None,
            block: false,
        }
    }
}

#[derive(Clone, Debug)]
struct Search {
    /// As typed, which the `/` register holds.
    text: String,
    pattern: regex::Regex,
    back: bool,
}

thread_local! {
    static YANKED: RefCell<Option<Yank>> = const { RefCell::new(None) };
    /// `"0`, `"a` to `"z`, and the read-only `"/`, `":`, and `".`. They
    /// are the app's, so every note page reads the same ones, as Vim's
    /// are every buffer's.
    static REGISTERS: RefCell<HashMap<char, Yank>> = RefCell::new(HashMap::new());
    /// The keys `q` recorded, by register, with the register's text they
    /// were recorded as. A register's text is its macro, as in Vim; the
    /// keys stand in for it only while the register still holds that
    /// text, as they keep the arrows, which text can't.
    static MACROS: RefCell<HashMap<char, (String, Vec<Key>)>> = RefCell::new(HashMap::new());
}

/// The flat text, the note's revision it was read at, and its blocks.
type KeptFlat = (Rev, Range<usize>, Rc<Flat>);

/// The most a count goes to, so a slip of the keys can't hang the app.
const MOST: usize = 9_999;

/// What a code block's line takes for one `>`; other lines take a tab.
const CODE_INDENT: &str = "    ";

#[derive(Debug)]
pub struct Vim {
    pub mode: Mode,
    pending: Pending,
    /// Visual's anchor and cursor.
    visual: Option<(Point, Point)>,
    /// The selection Visual last showed, to tell when a click changed it.
    shown: Option<Selection>,
    /// The last Visual selection and whether it took lines, for `gv`.
    last_visual: Option<(Point, Point, bool)>,
    last_find: Option<Find>,
    last_search: Option<Search>,
    last_change: Option<Change>,
    typing: Option<Typing>,
    /// What each character Replace wrote over was, for `Backspace`.
    replaced: Vec<Option<String>>,
    replaying: bool,
    flat: RefCell<Option<KeptFlat>>,
    /// Visual is a block: `Ctrl+V`. The mode stays `Visual { line: false
    /// }`, so every motion moves its cursor as Visual's.
    block: bool,
    /// `$` in a block: every line to its end.
    block_end: bool,
    /// `m{a-z}`, on this page.
    marks: HashMap<char, Point>,
    /// Where the cursor was before the last jump, for `''` and ``` `` ```.
    jumped: Option<Point>,
    /// `q` is recording into this register.
    recording: Option<(char, Vec<Key>)>,
    /// How deep `@` is playing, and how many keys it played.
    playing: usize,
    played: usize,
    /// How long the note's text was when the outer `@` began, which its
    /// growth is measured from.
    play_start: usize,
    /// A command failed while `@` played: a motion that couldn't move, an
    /// operator with nothing to take, a pattern not found. Playing stops
    /// there, as Vim's does.
    failed: bool,
    last_played: Option<char>,
    /// The `:` line to run, and the last one run.
    ex_line: String,
    last_ex: Option<String>,
    /// What the foot says after a command, until the next key.
    message: Option<String>,
    /// The screen's first and last lines in the flat text, read for `H`,
    /// `M`, and `L`.
    screen: Option<(usize, usize)>,
    /// The register the command running names, `"x`.
    reg: Option<char>,
    /// The command running yanks, so `"0` takes its text.
    yanking: bool,
    /// The last Visual was a block, for `gv`.
    last_block: bool,
    /// Insert or Replace holds the undo step its command began, which
    /// leaving it releases once.
    insert_hold: bool,
}

impl Default for Vim {
    fn default() -> Self {
        Vim {
            mode: Mode::Normal,
            pending: Pending::default(),
            visual: None,
            shown: None,
            last_visual: None,
            last_find: None,
            last_search: None,
            last_change: None,
            typing: None,
            replaced: vec![],
            replaying: false,
            flat: RefCell::new(None),
            block: false,
            block_end: false,
            marks: HashMap::new(),
            jumped: None,
            recording: None,
            playing: 0,
            played: 0,
            play_start: 0,
            failed: false,
            last_played: None,
            ex_line: String::new(),
            last_ex: None,
            message: None,
            screen: None,
            reg: None,
            yanking: false,
            last_block: false,
            insert_hold: false,
        }
    }
}

impl Vim {
    /// The keys of a command not yet whole, as Vim's `showcmd` shows them,
    /// or what the last command said.
    pub fn typed(&self) -> &str {
        match (&self.pending.typed, &self.message) {
            (typed, Some(message)) if typed.is_empty() => message,
            (typed, _) => typed,
        }
    }

    /// The mode's name for the note's foot, with "recording" while `q`
    /// records, as Vim shows it.
    pub fn label(&self) -> String {
        let mode = match self.mode {
            Mode::Visual { line: false } if self.block => "VISUAL BLOCK",
            mode => mode.label(),
        };
        match &self.recording {
            Some((register, _)) => format!("{mode}   recording @{register}"),
            None => mode.to_owned(),
        }
    }

    /// Gives up the undo hold Insert or Replace keeps open, as when the
    /// page loses focus, closes, or Vim is turned off. True when it held
    /// one, which the caller releases; later calls give false, so it is
    /// released once.
    pub fn let_go(&mut self) -> bool {
        std::mem::take(&mut self.insert_hold)
    }

    /// Where Visual's cursor is, which the block caret shows.
    pub fn visual_cursor(&self) -> Option<Point> {
        self.visual.map(|(_, cursor)| cursor)
    }

    /// A Visual block's lines past the one the selection shows, each from
    /// its first column to its last, which the page paints as selected.
    pub fn block_rows(&self, host: &impl Host) -> Vec<(Point, Point)> {
        if !self.block || !matches!(self.mode, Mode::Visual { .. }) {
            return vec![];
        }
        let flat = self.flat(host);
        let Some(cursor) = self.visual.and_then(|(_, at)| flat.at(at)) else {
            return vec![];
        };
        let cursor_line = flat.line_start(cursor);
        self.block_ranges(&flat)
            .into_iter()
            .filter(|(line, a, b)| *line != cursor_line && a < b)
            .map(|(_, a, b)| (flat.point(a), flat.point(b)))
            .collect()
    }

    /// Reads one key. False leaves it to the app.
    pub fn key(&mut self, key: Key, host: &mut impl Host) -> bool {
        self.message = None;
        if self.playing == 0 {
            self.failed = false;
        }
        if self.playing == 0
            && let Some((_, keys)) = &mut self.recording
        {
            keys.push(key);
        }
        match self.mode {
            Mode::Insert => {
                match key {
                    Key::Esc => self.leave_insert(host),
                    Key::CtrlW => self.delete_word_back(host),
                    _ => return false,
                }
                return true;
            }
            Mode::Replace => {
                return match key {
                    Key::Esc => {
                        self.leave_insert(host);
                        true
                    }
                    Key::Char(c) => {
                        self.overwrite(host, c);
                        true
                    }
                    Key::Backspace => {
                        self.unwrite(host);
                        true
                    }
                    _ => {
                        self.replaced.clear();
                        false
                    }
                };
            }
            _ => {}
        }
        if host.selection().is_none() {
            return false;
        }
        self.sync(host);
        if key == Key::Esc
            && matches!(self.mode, Mode::Visual { .. })
            && self.pending.typed.is_empty()
        {
            self.leave_visual(host);
            return true;
        }
        // Down, as the app's, goes on to a new line after a last table or
        // code block. `j` doesn't, nor a macro's Down.
        if key == Key::Down
            && self.mode == Mode::Normal
            && self.playing == 0
            && self.pending.typed.is_empty()
            && host.spare_line()
        {
            return true;
        }
        let visual = matches!(self.mode, Mode::Visual { .. });
        match self.feed(key, visual) {
            Fed::More => true,
            Fed::Dropped => {
                self.pending = Pending::default();
                self.failed |= key != Key::Esc;
                true
            }
            Fed::Pass => false,
            Fed::Done(command) => {
                self.pending = Pending::default();
                self.run(command, host);
                true
            }
        }
    }

    /// Visual follows a click: a new selection starts it again from there,
    /// and a click that leaves a caret ends it. In Normal a dragged
    /// selection starts Visual.
    fn sync(&mut self, host: &mut impl Host) {
        let Some(selection) = host.selection() else {
            return;
        };
        match self.mode {
            Mode::Visual { .. } if Some(selection) != self.shown => {
                self.pending = Pending::default();
                self.block = false;
                self.block_end = false;
                if selection.is_caret() {
                    self.end_visual();
                    self.place_caret(host, selection.head);
                } else {
                    self.start_visual_from(host, selection);
                }
            }
            Mode::Normal if !selection.is_caret() => {
                self.pending = Pending::default();
                self.mode = Mode::Visual { line: false };
                self.start_visual_from(host, selection);
            }
            // A click past a line's end leaves the caret there; Normal's
            // caret sits on the last character, as in Vim.
            Mode::Normal => {
                let flat = self.flat(host);
                if let Some(at) = flat.at(selection.head)
                    && normal_spot(&flat, at) != at
                {
                    let kept = flat.point(normal_spot(&flat, at));
                    host.set_selection(Selection::caret(kept), true);
                }
            }
            _ => {}
        }
    }

    fn start_visual_from(&mut self, host: &mut impl Host, selection: Selection) {
        let flat = self.flat(host);
        let (Some(anchor), Some(head)) = (flat.at(selection.anchor), flat.at(selection.head))
        else {
            return;
        };
        let cursor = match head > anchor {
            true => flat.prev(head),
            false => head,
        };
        self.visual = Some((flat.point(anchor), flat.point(cursor)));
        self.show_visual(host, &flat);
    }

    fn feed(&mut self, key: Key, visual: bool) -> Fed {
        // `:` reads a line of text before `Enter`.
        if let Some(mut text) = self.pending.ex.take() {
            return match key {
                Key::Esc => Fed::Dropped,
                Key::Enter => {
                    self.ex_line = text;
                    self.done(Cmd::Ex)
                }
                Key::Backspace => match text.pop() {
                    Some(_) => {
                        self.pending.typed.pop();
                        self.pending.ex = Some(text);
                        Fed::More
                    }
                    None => Fed::Dropped,
                },
                Key::Char(c) => {
                    text.push(c);
                    self.pending.typed.push(c);
                    self.pending.ex = Some(text);
                    Fed::More
                }
                _ => {
                    self.pending.ex = Some(text);
                    Fed::More
                }
            };
        }
        // `/` and `?` read a line of text before `Enter`.
        if let Some((back, mut text)) = self.pending.search.take() {
            return match key {
                Key::Esc => Fed::Dropped,
                Key::Enter => {
                    let text = match text.is_empty() {
                        true => match &self.last_search {
                            Some(last) => last.text.clone(),
                            None => return Fed::Dropped,
                        },
                        false => text,
                    };
                    let Some(pattern) = ex::pattern(&text, None) else {
                        self.message = Some(ex::ExError::BadPattern.message());
                        return Fed::Dropped;
                    };
                    set_register('/', Yank::plain(text.clone(), false));
                    self.last_search = Some(Search {
                        text,
                        pattern,
                        back,
                    });
                    self.motion(Motion::Search { reverse: false })
                }
                Key::Backspace => match text.pop() {
                    Some(_) => {
                        self.pending.typed.pop();
                        self.pending.search = Some((back, text));
                        Fed::More
                    }
                    None => Fed::Dropped,
                },
                Key::Char(c) => {
                    text.push(c);
                    self.pending.typed.push(c);
                    self.pending.search = Some((back, text));
                    Fed::More
                }
                _ => {
                    self.pending.search = Some((back, text));
                    Fed::More
                }
            };
        }
        if let Key::Char(c) = key {
            self.pending.typed.push(c);
        }
        let p = &mut self.pending;
        if let Some(wait) = p.wait.take() {
            let Key::Char(c) = key else {
                return Fed::Dropped;
            };
            return match wait {
                Wait::Register => match register_name(c) {
                    Some(name) => {
                        self.pending.register = Some(name);
                        Fed::More
                    }
                    None => Fed::Dropped,
                },
                Wait::Mark if c.is_ascii_lowercase() => self.done(Cmd::SetMark(c)),
                Wait::Mark => Fed::Dropped,
                Wait::Jump { line } => self.motion(Motion::Mark { name: c, line }),
                Wait::Record => match register_name(c) {
                    Some(name) if name != '_' && name != '+' => self.done(Cmd::Record(name)),
                    _ => Fed::Dropped,
                },
                Wait::Play => match c {
                    '@' | ':' => self.done(Cmd::Play(c)),
                    c => match register_name(c) {
                        Some(name) => self.done(Cmd::Play(name)),
                        None => Fed::Dropped,
                    },
                },
                Wait::G => self.after_g(c, visual),
                Wait::Find(kind) => self.motion(Motion::Find(Find { kind, ch: c })),
                Wait::Replace if visual => self.done(Cmd::ReplaceSelection(c)),
                Wait::Replace => self.done(Cmd::Replace(c)),
                Wait::Object { around } => {
                    let kind = match c {
                        'w' => ObjectKind::Word { big: false },
                        'W' => ObjectKind::Word { big: true },
                        '"' | '\'' | '`' => ObjectKind::Quote(c),
                        '(' | ')' | 'b' => ObjectKind::Bracket(b'(', b')'),
                        '[' | ']' => ObjectKind::Bracket(b'[', b']'),
                        '{' | '}' | 'B' => ObjectKind::Bracket(b'{', b'}'),
                        '<' | '>' => ObjectKind::Bracket(b'<', b'>'),
                        'p' => ObjectKind::Para,
                        _ => return Fed::Dropped,
                    };
                    let object = Object { kind, around };
                    match self.pending.op {
                        Some(op) => self.done(Cmd::Operate(op, Target::Object(object))),
                        None if visual => self.done(Cmd::Select(object)),
                        None => Fed::Dropped,
                    }
                }
            };
        }
        let c = match key {
            Key::Char(c) => c,
            Key::Esc if p.typed.is_empty() => return Fed::Pass,
            Key::Esc => return Fed::Dropped,
            Key::Enter => '+',
            Key::Backspace => 'h',
            Key::Delete => 'x',
            Key::CtrlR => return self.done(Cmd::Redo),
            // Vim's `Tab` in Normal is `Ctrl+I`, forward in the jump list,
            // and there is no newer jump to go to: a macro stops there,
            // and never indents or moves the keyboard's focus.
            Key::Tab | Key::ShiftTab if self.playing > 0 => return Fed::Dropped,
            Key::CtrlW | Key::Tab | Key::ShiftTab if p.typed.is_empty() => return Fed::Pass,
            Key::CtrlW | Key::Tab | Key::ShiftTab => return Fed::Dropped,
            Key::Left => 'h',
            Key::Right => 'l',
            Key::Up => 'k',
            Key::Down => 'j',
            _ if p.op.is_some() => return Fed::Dropped,
            Key::CtrlV => return self.done(Cmd::Block),
            Key::CtrlD | Key::CtrlU | Key::CtrlF | Key::CtrlB => {
                let dir = match key {
                    Key::CtrlD | Key::CtrlF => Dir::Forward,
                    _ => Dir::Back,
                };
                let half = matches!(key, Key::CtrlD | Key::CtrlU);
                return self.done(Cmd::Scroll { dir, half });
            }
        };
        match c {
            '1'..='9' => return self.digit(c),
            '0' if p.count.is_some() => return self.digit(c),
            _ => {}
        }
        // `gUU`, `guu`, and `g~~` take the line.
        if let Some(Op::Case(case)) = p.op
            && c == case.letter()
        {
            return self.done(Cmd::Operate(Op::Case(case), Target::Lines));
        }
        let motion = match c {
            '0' => Some(Motion::LineStart),
            'h' => Some(Motion::Left),
            'l' | ' ' => Some(Motion::Right),
            'j' => Some(Motion::Down),
            'k' => Some(Motion::Up),
            '+' => Some(Motion::NextLine),
            '-' => Some(Motion::PrevLine),
            '_' => Some(Motion::ThisLine),
            'w' => Some(Motion::Word { big: false }),
            'W' => Some(Motion::Word { big: true }),
            'b' => Some(Motion::Back { big: false }),
            'B' => Some(Motion::Back { big: true }),
            'e' => Some(Motion::End { big: false }),
            'E' => Some(Motion::End { big: true }),
            '^' => Some(Motion::FirstBlankFree),
            '$' => Some(Motion::LineEnd),
            'G' => Some(Motion::LastLine),
            '{' => Some(Motion::ParaBack),
            '}' => Some(Motion::ParaNext),
            '%' => Some(Motion::Match),
            ';' => Some(Motion::Again { reverse: false }),
            ',' => Some(Motion::Again { reverse: true }),
            'n' => Some(Motion::Search { reverse: false }),
            'N' => Some(Motion::Search { reverse: true }),
            '*' => Some(Motion::Star { back: false }),
            '#' => Some(Motion::Star { back: true }),
            'H' => Some(Motion::Screen(Screen::Top)),
            'M' => Some(Motion::Screen(Screen::Middle)),
            'L' => Some(Motion::Screen(Screen::Bottom)),
            _ => None,
        };
        if let Some(motion) = motion {
            return self.motion(motion);
        }
        let p = &mut self.pending;
        if c == '/' || c == '?' {
            p.search = Some((c == '?', String::new()));
            return Fed::More;
        }
        if c == ':' && p.op.is_none() {
            // From Visual the line starts with the selection's lines.
            let start = match visual {
                true => "'<,'>",
                false => "",
            };
            p.typed.push_str(start);
            p.ex = Some(start.to_owned());
            return Fed::More;
        }
        let free = p.op.is_none();
        let wait = match c {
            'g' => Some(Wait::G),
            'f' => Some(Wait::Find(FindKind::To)),
            't' => Some(Wait::Find(FindKind::Till)),
            'F' => Some(Wait::Find(FindKind::Back)),
            'T' => Some(Wait::Find(FindKind::BackTill)),
            'r' if free => Some(Wait::Replace),
            'i' | 'a' if p.op.is_some() || visual => Some(Wait::Object { around: c == 'a' }),
            '"' if free => Some(Wait::Register),
            '`' | '\'' => Some(Wait::Jump { line: c == '\'' }),
            'm' if free && !visual => Some(Wait::Mark),
            'q' if free && !visual && self.recording.is_some() => {
                return self.done(Cmd::StopRecord);
            }
            'q' if free && !visual => Some(Wait::Record),
            '@' if free && !visual => Some(Wait::Play),
            _ => None,
        };
        if let Some(wait) = wait {
            p.wait = Some(wait);
            return Fed::More;
        }
        let op = match c {
            'd' => Some(Op::Delete),
            'c' => Some(Op::Change),
            'y' => Some(Op::Yank),
            '>' => Some(Op::Indent { out: false }),
            '<' => Some(Op::Indent { out: true }),
            _ => None,
        };
        if let Some(op) = op {
            return self.operator(op, visual);
        }
        if p.op.is_some() {
            return Fed::Dropped;
        }
        if visual {
            let cmd = match c {
                'x' => Cmd::OnSelection(Op::Delete),
                's' => Cmd::OnSelection(Op::Change),
                'S' | 'R' | 'C' => Cmd::OnLines(Op::Change),
                'D' | 'X' => Cmd::OnLines(Op::Delete),
                'Y' => Cmd::OnLines(Op::Yank),
                '~' => Cmd::OnSelection(Op::Case(Case::Toggle)),
                'u' => Cmd::OnSelection(Op::Case(Case::Lower)),
                'U' => Cmd::OnSelection(Op::Case(Case::Upper)),
                'J' => Cmd::JoinSelection { spaces: true },
                'p' => Cmd::PutOver { before: false },
                'P' => Cmd::PutOver { before: true },
                'o' | 'O' => Cmd::Swap,
                'v' => Cmd::Visual { line: false },
                'V' => Cmd::Visual { line: true },
                'I' if self.block => Cmd::BlockInsert { after: false },
                'A' if self.block => Cmd::BlockInsert { after: true },
                _ => return Fed::Dropped,
            };
            return self.done(cmd);
        }
        let cmd = match c {
            'i' => Cmd::Insert(Entry::Before),
            'a' => Cmd::Insert(Entry::After),
            'I' => Cmd::Insert(Entry::LineStart),
            'A' => Cmd::Insert(Entry::LineEnd),
            'o' => Cmd::Insert(Entry::Below),
            'O' => Cmd::Insert(Entry::Above),
            'x' => Cmd::Remove,
            's' => Cmd::Substitute,
            'S' => Cmd::Operate(Op::Change, Target::Lines),
            'X' => Cmd::Operate(Op::Delete, Target::Motion(Motion::Left)),
            'Y' => Cmd::Operate(Op::Yank, Target::Lines),
            'D' => Cmd::Operate(Op::Delete, Target::Motion(Motion::LineEnd)),
            'C' => Cmd::Operate(Op::Change, Target::Motion(Motion::LineEnd)),
            'R' => Cmd::ReplaceMode,
            'p' => Cmd::Put { before: false },
            'P' => Cmd::Put { before: true },
            'J' => Cmd::Join { spaces: true },
            '~' => Cmd::Case,
            'u' => Cmd::Undo,
            '.' => Cmd::Repeat,
            'v' => Cmd::Visual { line: false },
            'V' => Cmd::Visual { line: true },
            _ => return Fed::Dropped,
        };
        self.done(cmd)
    }

    /// An operator key: in Visual it acts at once, typed twice it takes
    /// the line, and otherwise it waits for a motion.
    fn operator(&mut self, op: Op, visual: bool) -> Fed {
        if visual {
            return self.done(Cmd::OnSelection(op));
        }
        let p = &mut self.pending;
        match p.op {
            Some(pending) if pending == op => self.done(Cmd::Operate(op, Target::Lines)),
            Some(_) => Fed::Dropped,
            None => {
                p.op = Some(op);
                p.op_count = p.count.take();
                Fed::More
            }
        }
    }

    /// The key after `g`.
    fn after_g(&mut self, c: char, visual: bool) -> Fed {
        let case = match c {
            'u' => Some(Case::Lower),
            'U' => Some(Case::Upper),
            '~' => Some(Case::Toggle),
            _ => None,
        };
        if let Some(case) = case {
            if let Some(Op::Case(pending)) = self.pending.op
                && pending == case
            {
                return self.done(Cmd::Operate(Op::Case(case), Target::Lines));
            }
            return self.operator(Op::Case(case), visual);
        }
        match c {
            'g' => self.motion(Motion::FirstLine),
            'e' => self.motion(Motion::EndBack { big: false }),
            'E' => self.motion(Motion::EndBack { big: true }),
            '_' => self.motion(Motion::LastBlankFree),
            'J' if self.pending.op.is_none() && visual => {
                self.done(Cmd::JoinSelection { spaces: false })
            }
            'J' if self.pending.op.is_none() => self.done(Cmd::Join { spaces: false }),
            'v' if self.pending.op.is_none() => self.done(Cmd::Reselect),
            _ => Fed::Dropped,
        }
    }

    fn digit(&mut self, c: char) -> Fed {
        let digit = c.to_digit(10).unwrap_or(0) as usize;
        let count = self.pending.count.unwrap_or(0) * 10 + digit;
        self.pending.count = Some(count.min(MOST));
        Fed::More
    }

    fn motion(&mut self, motion: Motion) -> Fed {
        match self.pending.op {
            Some(op) => self.done(Cmd::Operate(op, Target::Motion(motion))),
            None => self.done(Cmd::Move(motion)),
        }
    }

    fn done(&mut self, cmd: Cmd) -> Fed {
        let p = &self.pending;
        let count = match (p.op_count, p.count) {
            (None, None) => None,
            (a, b) => Some((a.unwrap_or(1) * b.unwrap_or(1)).min(MOST)),
        };
        Fed::Done(Command {
            cmd,
            count,
            register: p.register,
        })
    }

    #[cfg(test)]
    pub(super) fn flat_for_tests(&self, host: &impl Host) -> Rc<Flat> {
        self.flat(host)
    }

    /// The page as flat text, kept until the note changes, so a motion
    /// doesn't read the whole page again.
    fn flat(&self, host: &impl Host) -> Rc<Flat> {
        let key = (host.doc().rev(), host.blocks());
        let mut kept = self.flat.borrow_mut();
        if let Some((rev, blocks, flat)) = kept.as_ref()
            && (*rev, blocks.clone()) == key
        {
            return flat.clone();
        }
        let flat = Rc::new(Flat::of(host.doc(), key.1.clone()));
        *kept = Some((key.0, key.1, flat.clone()));
        flat
    }

    /// Where the cursor is in `flat`: Visual's own, else the caret.
    fn cursor(&self, host: &impl Host, flat: &Flat) -> Option<usize> {
        match (self.mode, self.visual) {
            (Mode::Visual { .. }, Some((_, cursor))) => flat.at(cursor),
            _ => flat.at(host.selection()?.head),
        }
    }

    pub fn run(&mut self, command: Command, host: &mut impl Host) {
        let flat = self.flat(host);
        if flat.spans.is_empty() {
            return;
        }
        let Some(cursor) = self.cursor(host, &flat) else {
            return;
        };
        let n = command.times();
        self.reg = command.register;
        if self.records(command.cmd)
            && !self.replaying
            && !self.block
            && !enters_insert(command.cmd)
        {
            self.last_change = Some(Change {
                command,
                text: None,
                visual: self.visual_size(&flat),
            });
        }
        if uses_screen(command.cmd) {
            self.screen = self.screen_lines(host, &flat);
        }
        match command.cmd {
            Cmd::Move(motion @ (Motion::Up | Motion::Down)) => {
                let dir = match motion {
                    Motion::Up => Dir::Back,
                    _ => Dir::Forward,
                };
                let moved = self.rows(host, &flat, cursor, dir, n);
                self.failed |= moved == 0;
            }
            Cmd::Move(motion) => {
                if self.block {
                    self.block_end = motion == Motion::LineEnd;
                }
                let reach = self.reach(&flat, cursor, motion, command.count, false);
                self.failed |= reach.is_none();
                if let Some(reach) = reach {
                    let at = match reach.how {
                        How::Lines => flat.first_blank_free(reach.at),
                        _ => reach.at,
                    };
                    if is_jump(motion) && at != cursor {
                        self.jumped = Some(flat.point(cursor));
                    }
                    self.move_to(host, &flat, at);
                    // `l` on a line's last character reaches past it and
                    // lands back on it, and `h` at column 0 stays: Vim
                    // calls both a failure.
                    self.failed |= relative(motion) && self.cursor(host, &flat) == Some(cursor);
                }
            }
            Cmd::Scroll { dir, half } => {
                if matches!(self.mode, Mode::Visual { .. }) {
                    host.set_selection(Selection::caret(flat.point(cursor)), true);
                }
                for _ in 0..n {
                    let before = host.selection();
                    host.page(dir, half);
                    if host.selection() == before {
                        break;
                    }
                }
                self.after_rows(host, &flat);
            }
            Cmd::SetMark(name) => {
                self.marks.insert(name, flat.point(cursor));
            }
            Cmd::Record(name) => {
                self.recording = Some((name, vec![]));
            }
            Cmd::StopRecord => {
                if let Some((name, mut keys)) = self.recording.take() {
                    // The `q` that stopped it.
                    keys.pop();
                    // A capital adds to what the register plays already.
                    if name.is_ascii_uppercase() {
                        let mut was = macro_keys(name.to_ascii_lowercase()).unwrap_or_default();
                        was.extend(keys);
                        keys = was;
                    }
                    record_macro(name.to_ascii_lowercase(), keys);
                }
            }
            Cmd::Play(name) => self.play(host, name, n),
            Cmd::Ex => {
                let line = std::mem::take(&mut self.ex_line);
                self.run_ex(host, &flat, cursor, &line);
            }
            Cmd::Block => self.start_block(host, &flat, cursor),
            Cmd::BlockInsert { after } => self.block_insert(host, &flat, after, command),
            Cmd::OnSelection(op) | Cmd::OnLines(op) if self.block => {
                let to_end = matches!(command.cmd, Cmd::OnLines(_));
                self.block_op(host, &flat, op, to_end, command);
            }
            Cmd::ReplaceSelection(ch) if self.block => {
                let ranges = self.block_ranges(&flat);
                let top_left = top_left(&ranges);
                self.end_visual();
                let spans: Vec<(usize, usize)> = ranges.iter().map(|(_, a, b)| (*a, *b)).collect();
                self.rewrite_all(host, &flat, &spans, |text| replaced_with(text, ch));
                let flat = self.flat(host);
                self.place(host, &flat, top_left.min(flat.len()));
            }
            Cmd::PutOver { .. } if self.block => {
                let Some(yank) = self.yanked(host) else {
                    return;
                };
                let ranges = self.block_ranges(&flat);
                let top_left = top_left(&ranges);
                self.end_visual();
                host.hold();
                for (_, a, b) in ranges.iter().rev() {
                    delete_chars(host, &flat, *a, *b);
                }
                let flat = self.flat(host);
                self.put(host, &flat, top_left.min(flat.len()), true, n, yank);
                host.release();
            }
            Cmd::Operate(op, target) => {
                let Some(region) = self.region(&flat, cursor, op, target, command.count) else {
                    self.failed = true;
                    return;
                };
                self.operate(host, &flat, cursor, op, region, command, None);
            }
            Cmd::Insert(entry) => self.insert(host, &flat, cursor, entry, command),
            Cmd::Remove | Cmd::Substitute => {
                let end = flat.line_end(cursor);
                let mut to = cursor;
                for _ in 0..n {
                    if to < end {
                        to = flat.next(to);
                    }
                }
                let op = match command.cmd {
                    Cmd::Remove => Op::Delete,
                    _ => Op::Change,
                };
                match (to > cursor, op) {
                    (true, _) => self.operate(
                        host,
                        &flat,
                        cursor,
                        op,
                        Region::Chars(cursor, to),
                        command,
                        None,
                    ),
                    // `s` on an empty line only starts Insert.
                    (false, Op::Change) => {
                        host.hold();
                        self.begin_insert(host, flat.point(cursor), command, None);
                    }
                    (false, _) => {}
                }
            }
            Cmd::ReplaceMode => {
                host.hold();
                self.begin_insert(host, flat.point(cursor), command, None);
                self.mode = Mode::Replace;
                self.replaced.clear();
            }
            Cmd::Put { before } => {
                if let Some(yank) = self.yanked(host) {
                    host.hold();
                    self.put(host, &flat, cursor, before, n, yank);
                    host.release();
                }
            }
            Cmd::Join { spaces } => {
                let line = flat.line_start(cursor);
                self.join(host, line, cursor, n.max(2) - 1, spaces);
            }
            Cmd::Replace(ch) => {
                let end = flat.line_end(cursor);
                let mut to = cursor;
                for _ in 0..n {
                    if to >= end {
                        self.failed = true;
                        return;
                    }
                    to = flat.next(to);
                }
                let grown = self.rewrite(host, &flat, cursor, to, |text| replaced_with(text, ch));
                let flat = self.flat(host);
                let last = flat.prev((to as isize + grown) as usize);
                self.place(host, &flat, last.max(cursor));
            }
            Cmd::Case => {
                let end = flat.line_end(cursor);
                let mut to = cursor;
                for _ in 0..n {
                    if to < end {
                        to = flat.next(to);
                    }
                }
                if to == cursor {
                    return;
                }
                let grown = self.rewrite(host, &flat, cursor, to, |text| Case::Toggle.apply(text));
                let flat = self.flat(host);
                self.place(host, &flat, (to as isize + grown) as usize);
            }
            Cmd::Undo | Cmd::Redo => {
                // Inside `@`, undo steps only through what the macro did,
                // and the hold stays: `u` takes back the macro's own last
                // change. With none to take back, the macro stops there.
                let held = self.playing > 0;
                for ix in 0..n {
                    let stepped = match command.cmd {
                        Cmd::Undo => host.undo(held),
                        _ => host.redo(held),
                    };
                    if !stepped {
                        self.failed |= held && ix == 0;
                        break;
                    }
                }
                self.settle(host);
            }
            Cmd::Repeat => self.repeat(host, command.count),
            Cmd::Visual { line } => self.visual(host, &flat, cursor, line),
            Cmd::Reselect => {
                if let Some((anchor, at, line)) = self.last_visual {
                    self.mode = Mode::Visual { line };
                    self.block = self.last_block && !line;
                    self.visual = Some((anchor, at));
                    self.show_visual(host, &flat);
                }
            }
            Cmd::OnSelection(op) | Cmd::OnLines(op) => {
                let lines = matches!(command.cmd, Cmd::OnLines(_));
                let Some((region, from)) = self.selected(&flat, lines) else {
                    return;
                };
                let size = self.visual_size(&flat);
                self.end_visual();
                self.operate(host, &flat, from, op, region, command, size);
            }
            Cmd::JoinSelection { spaces } => {
                let Some((region, from)) = self.selected(&flat, true) else {
                    return;
                };
                self.end_visual();
                let Region::Lines(first, last) = region else {
                    return;
                };
                let times = flat.text[first..last].matches('\n').count().max(1);
                self.join(host, first, from, times, spaces);
            }
            Cmd::ReplaceSelection(ch) => {
                let Some((region, from)) = self.selected(&flat, false) else {
                    return;
                };
                self.end_visual();
                let (a, b) = chars_of(&flat, region);
                self.rewrite(host, &flat, a, b, |text| replaced_with(text, ch));
                let flat = self.flat(host);
                self.place(host, &flat, from);
            }
            Cmd::PutOver { before } => self.put_over(host, &flat, before, n),
            Cmd::Swap => {
                if let Some((anchor, at)) = self.visual {
                    self.visual = Some((at, anchor));
                    self.show_visual(host, &flat);
                }
            }
            Cmd::Select(object) => {
                let Some(region) = self.object(&flat, cursor, object) else {
                    return;
                };
                let (from, to) = match region {
                    Region::Chars(from, to) => (from, flat.prev(to).max(from)),
                    Region::Lines(first, last) => {
                        self.mode = Mode::Visual { line: true };
                        (first, flat.line_end(last))
                    }
                };
                self.visual = Some((flat.point(from), flat.point(to)));
                self.show_visual(host, &flat);
            }
        }
    }

    /// Whether `.` makes this command again.
    fn records(&self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::Operate(op, _) | Cmd::OnSelection(op) | Cmd::OnLines(op) => op != Op::Yank,
            Cmd::Remove
            | Cmd::Substitute
            | Cmd::ReplaceMode
            | Cmd::Put { .. }
            | Cmd::Join { .. }
            | Cmd::JoinSelection { .. }
            | Cmd::Replace(_)
            | Cmd::ReplaceSelection(_)
            | Cmd::PutOver { .. }
            | Cmd::Case
            | Cmd::Insert(_) => true,
            _ => false,
        }
    }

    /// How much Visual holds, for `.`: characters on one line, or lines.
    fn visual_size(&self, flat: &Flat) -> Option<Size> {
        let (anchor, at) = self.visual?;
        let (anchor, at) = (flat.at(anchor)?, flat.at(at)?);
        let (from, to) = (anchor.min(at), anchor.max(at));
        let lines = flat.text[from..to].matches('\n').count() + 1;
        match self.mode {
            Mode::Visual { line: false } if lines == 1 => Some(Size::Chars(
                flat.text[from..flat.next(to).max(from)]
                    .graphemes(true)
                    .count(),
            )),
            Mode::Visual { .. } => Some(Size::Lines(lines)),
            _ => None,
        }
    }

    /// Visual's selection as a region, and where it starts.
    fn selected(&self, flat: &Flat, lines: bool) -> Option<(Region, usize)> {
        let (anchor, at) = self.visual?;
        let (anchor, at) = (flat.at(anchor)?, flat.at(at)?);
        let (from, to) = (anchor.min(at), anchor.max(at));
        let region = match lines || self.mode == (Mode::Visual { line: true }) {
            true => Region::Lines(flat.line_start(from), flat.line_start(to)),
            false => Region::Chars(from, flat.next(to).max(from)),
        };
        Some((region, from))
    }

    /// `j` and `k` by rows on screen. In Normal the caret keeps off a
    /// line's end.
    fn rows(
        &mut self,
        host: &mut impl Host,
        flat: &Flat,
        cursor: usize,
        dir: Dir,
        n: usize,
    ) -> usize {
        if matches!(self.mode, Mode::Visual { .. }) {
            host.set_selection(Selection::caret(flat.point(cursor)), true);
        }
        let moved = host.rows(dir, n);
        // No row to go to: the cursor stays where it was, even if the host
        // went to the row's edge as the app's Up and Down do.
        if moved == 0 {
            host.set_selection(Selection::caret(flat.point(cursor)), true);
        }
        self.after_rows(host, flat);
        moved
    }

    /// After the caret moved by rows on screen: Visual's cursor follows
    /// it, and Normal's keeps off a line's end.
    fn after_rows(&mut self, host: &mut impl Host, flat: &Flat) {
        let Some(head) = host.selection().and_then(|s| flat.at(s.head)) else {
            return;
        };
        match self.mode {
            Mode::Visual { .. } => {
                if let Some((anchor, _)) = self.visual {
                    self.visual = Some((anchor, flat.point(head)));
                }
                self.show_visual(host, flat);
            }
            _ => {
                let kept = normal_spot(flat, head);
                if kept != head {
                    host.set_selection(Selection::caret(flat.point(kept)), true);
                }
            }
        }
    }

    fn move_to(&mut self, host: &mut impl Host, flat: &Flat, at: usize) {
        match self.mode {
            Mode::Visual { .. } => {
                if let Some((anchor, _)) = self.visual {
                    let at = flat.snap(at).min(flat.last_char(at));
                    self.visual = Some((anchor, flat.point(at)));
                }
                self.show_visual(host, flat);
            }
            _ => self.place(host, flat, at),
        }
    }

    fn place(&mut self, host: &mut impl Host, flat: &Flat, at: usize) {
        let at = normal_spot(flat, at.min(flat.len()));
        host.set_selection(Selection::caret(flat.point(at)), false);
    }

    fn place_caret(&mut self, host: &mut impl Host, at: Point) {
        let flat = self.flat(host);
        if let Some(at) = flat.at(at) {
            self.place(host, &flat, at);
        }
    }

    /// After an edit or an undo: Normal's caret on a character.
    fn settle(&mut self, host: &mut impl Host) {
        if let Some(head) = host.selection().map(|s| s.head) {
            self.place_caret(host, head);
        }
    }

    fn show_visual(&mut self, host: &mut impl Host, flat: &Flat) {
        let Some((anchor, cursor)) = self.visual else {
            return;
        };
        let (Some(anchor), Some(cursor)) = (flat.at(anchor), flat.at(cursor)) else {
            return;
        };
        // A block in a table or a card goes by lines, as its cells and
        // faces are no columns of text.
        if self.block && !self.block_fits(host, flat, anchor, cursor) {
            self.block = false;
            self.block_end = false;
            self.mode = Mode::Visual { line: true };
            self.message = Some("Blocks are lines in tables and cards".to_owned());
        }
        let selection = match self.mode {
            // A block shows its cursor's line as the selection, and its
            // other lines paint from `block_rows`.
            _ if self.block => {
                let line = flat.line_start(cursor);
                let (_, a, b) = self
                    .block_ranges(flat)
                    .into_iter()
                    .find(|(start, _, _)| *start == line)
                    .unwrap_or((line, cursor, flat.next(cursor)));
                match cursor >= anchor {
                    true => Selection {
                        anchor: flat.point(a),
                        head: flat.point(b),
                    },
                    false => Selection {
                        anchor: flat.point(b),
                        head: flat.point(a),
                    },
                }
            }
            Mode::Visual { line: true } => {
                let (top, bottom) = (anchor.min(cursor), anchor.max(cursor));
                let (start, end) = (flat.line_start(top), flat.line_end(bottom));
                match cursor >= anchor {
                    true => Selection {
                        anchor: flat.point(start),
                        head: flat.point(end),
                    },
                    false => Selection {
                        anchor: flat.point(end),
                        head: flat.point(start),
                    },
                }
            }
            _ => match cursor >= anchor {
                true => Selection {
                    anchor: flat.point(anchor),
                    head: flat.point(flat.next(cursor).min(flat.line_end(cursor).max(cursor))),
                },
                false => Selection {
                    anchor: flat.point(flat.next(anchor).min(flat.line_end(anchor).max(anchor))),
                    head: flat.point(cursor),
                },
            },
        };
        // An empty line's selection is a caret, which would end Visual;
        // it shows from the line before instead.
        let selection = match selection.is_caret() {
            true => Selection {
                anchor: flat.point(flat.prev(flat.at(selection.head).unwrap_or(0))),
                head: selection.head,
            },
            false => selection,
        };
        host.set_selection(selection, true);
        self.shown = host.selection();
    }

    fn visual(&mut self, host: &mut impl Host, flat: &Flat, cursor: usize, line: bool) {
        if self.block {
            self.block = false;
            self.block_end = false;
            self.mode = Mode::Visual { line };
            self.show_visual(host, flat);
            return;
        }
        match self.mode {
            Mode::Visual { line: now } if now == line => self.leave_visual(host),
            Mode::Visual { .. } => {
                self.mode = Mode::Visual { line };
                self.show_visual(host, flat);
            }
            _ => {
                self.mode = Mode::Visual { line };
                let at = flat.point(cursor);
                self.visual = Some((at, at));
                self.show_visual(host, flat);
            }
        }
    }

    /// Back to Normal, keeping the selection for `gv`.
    fn end_visual(&mut self) {
        if let (Some((anchor, at)), Mode::Visual { line }) = (self.visual, self.mode) {
            self.last_visual = Some((anchor, at, line));
            self.last_block = self.block;
        }
        self.block = false;
        self.block_end = false;
        self.mode = Mode::Normal;
        self.visual = None;
        self.shown = None;
    }

    fn leave_visual(&mut self, host: &mut impl Host) {
        let cursor = self.visual.map(|(_, cursor)| cursor);
        self.end_visual();
        if let Some(cursor) = cursor {
            self.place_caret(host, cursor);
        }
    }

    // Motions.

    fn reach(
        &mut self,
        flat: &Flat,
        cursor: usize,
        motion: Motion,
        count: Option<usize>,
        op: bool,
    ) -> Option<Reach> {
        let n = count.unwrap_or(1);
        let exclusive = |at| {
            Some(Reach {
                at,
                how: How::Exclusive,
            })
        };
        let inclusive = |at| {
            Some(Reach {
                at,
                how: How::Inclusive,
            })
        };
        let lines = |at| {
            Some(Reach {
                at,
                how: How::Lines,
            })
        };
        let line_by = |by: isize| {
            let at = flat.line_by(cursor, by);
            (at != flat.line_start(cursor)).then_some(Reach {
                at,
                how: How::Lines,
            })
        };
        match motion {
            Motion::Left => {
                let start = flat.line_start(cursor);
                let mut at = cursor;
                for _ in 0..n {
                    if at > start {
                        at = flat.prev(at);
                    }
                }
                (at != cursor || !op).then_some(Reach {
                    at,
                    how: How::Exclusive,
                })
            }
            Motion::Right => {
                let end = flat.line_end(cursor);
                let mut at = cursor;
                for _ in 0..n {
                    if at < end {
                        at = flat.next(at);
                    }
                }
                (at != cursor || !op).then_some(Reach {
                    at,
                    how: How::Exclusive,
                })
            }
            Motion::Up | Motion::PrevLine => line_by(-(n as isize)),
            Motion::Down | Motion::NextLine => line_by(n as isize),
            Motion::ThisLine => lines(flat.line_by(cursor, n as isize - 1)),
            Motion::Word { big } => {
                let mut at = cursor;
                for _ in 0..n {
                    at = next_word(flat, at, big);
                }
                exclusive(at)
            }
            Motion::Back { big } => {
                let mut at = cursor;
                for _ in 0..n {
                    at = prev_word(flat, at, big);
                }
                exclusive(at)
            }
            Motion::End { big } => {
                let mut at = cursor;
                for _ in 0..n {
                    at = word_end(flat, at, big);
                }
                inclusive(at)
            }
            Motion::EndBack { big } => {
                let mut at = cursor;
                for _ in 0..n {
                    at = word_end_back(flat, at, big);
                }
                inclusive(at)
            }
            Motion::LineStart => exclusive(flat.line_start(cursor)),
            Motion::FirstBlankFree => exclusive(flat.first_blank_free(cursor)),
            Motion::LineEnd => {
                let line = flat.line_by(cursor, n as isize - 1);
                exclusive(flat.line_end(line))
            }
            Motion::LastBlankFree => {
                let line = flat.line_by(cursor, n as isize - 1);
                inclusive(last_blank_free(flat, line))
            }
            Motion::FirstLine => lines(match count {
                Some(n) => flat.line_at(n - 1),
                None => 0,
            }),
            Motion::LastLine => lines(match count {
                Some(n) => flat.line_at(n - 1),
                None => flat.last_line(),
            }),
            Motion::ParaNext => {
                let mut at = cursor;
                for _ in 0..n {
                    at = para_next(flat, at);
                }
                exclusive(at)
            }
            Motion::ParaBack => {
                let mut at = cursor;
                for _ in 0..n {
                    at = para_back(flat, at);
                }
                exclusive(at)
            }
            Motion::Match => inclusive(match_bracket(flat, cursor)?),
            Motion::Find(find) => {
                let reach = find_in_line(flat, cursor, find, n, false)?;
                self.last_find = Some(find);
                Some(reach)
            }
            Motion::Again { reverse } => {
                let mut find = self.last_find?;
                if reverse {
                    find.kind = find.kind.reversed();
                }
                find_in_line(flat, cursor, find, n, true)
            }
            Motion::Search { reverse } => {
                let search = self.last_search.as_ref()?;
                let back = search.back != reverse;
                exclusive(self::search(flat, cursor, &search.pattern, back, n)?)
            }
            Motion::Star { back } => {
                let (start, end) = word_here(flat, cursor)?;
                let text = flat.text[start..end].to_owned();
                let pattern = ex::word(&text)?;
                let found = self::search(flat, start, &pattern, back, n);
                let typed = format!("\\<{text}\\>");
                set_register('/', Yank::plain(typed.clone(), false));
                self.last_search = Some(Search {
                    text: typed,
                    pattern,
                    back,
                });
                exclusive(found?)
            }
            Motion::Screen(screen) => {
                let (top, bottom) = self.screen?;
                let shown = flat.text[top..bottom].matches('\n').count();
                let down = (n - 1).min(shown) as isize;
                lines(match screen {
                    Screen::Top => flat.line_by(top, down),
                    Screen::Middle => flat.line_by(top, (shown / 2) as isize),
                    Screen::Bottom => flat.line_by(bottom, -down),
                })
            }
            Motion::Mark { name, line } => {
                let at = self.mark_at(flat, name)?;
                match line {
                    true => lines(at),
                    false => exclusive(at),
                }
            }
        }
    }

    fn region(
        &mut self,
        flat: &Flat,
        cursor: usize,
        op: Op,
        target: Target,
        count: Option<usize>,
    ) -> Option<Region> {
        let n = count.unwrap_or(1);
        match target {
            Target::Lines => {
                let first = flat.line_start(cursor);
                Some(Region::Lines(first, flat.line_by(first, n as isize - 1)))
            }
            Target::Object(object) => {
                let mut region = self.object(flat, cursor, object)?;
                for _ in 1..n {
                    if let Region::Lines(first, last) = region {
                        region = Region::Lines(first, flat.line_by(last, 1));
                    }
                }
                Some(region)
            }
            Target::Motion(motion) => {
                // `cw` on a word changes to the end of that word, even a
                // word of one character, and a count takes the next words.
                if let Motion::Word { big } = motion
                    && op == Op::Change
                    && flat.class(cursor, big) != Class::Blank
                {
                    let class = flat.class(cursor, big);
                    let mut at = cursor;
                    while flat.next(at) < flat.len() && flat.class(flat.next(at), big) == class {
                        at = flat.next(at);
                    }
                    for _ in 1..n {
                        at = word_end(flat, at, big);
                    }
                    return Some(Region::Chars(cursor, flat.next(at)));
                }
                // `dh` at a line's start and `dl` on an empty line take an
                // empty region and don't fail, as in Vim; only `h` and `l`
                // alone fail there.
                let sideways = matches!(motion, Motion::Left | Motion::Right);
                let Some(mut reach) = self.reach(flat, cursor, motion, count, true) else {
                    return sideways.then_some(Region::Chars(cursor, cursor));
                };
                // A motion that can't move takes nothing, as `dj` on the
                // last line does in Vim.
                if reach.at == cursor && relative(motion) {
                    return sideways.then_some(Region::Chars(cursor, cursor));
                }
                // `dw` on a line's last word stops at the line's end.
                if matches!(motion, Motion::Word { .. })
                    && flat.line_start(reach.at) > flat.line_start(cursor)
                    && reach.at <= flat.first_blank_free(reach.at)
                {
                    reach.at = flat.line_start(reach.at) - 1;
                }
                let (from, to) = (cursor.min(reach.at), cursor.max(reach.at));
                match reach.how {
                    How::Lines => Some(Region::Lines(flat.line_start(from), flat.line_start(to))),
                    How::Inclusive => Some(Region::Chars(from, flat.next(to))),
                    How::Exclusive => {
                        // A motion that stays where it is, as `$` on an
                        // empty line or `0` at its start, takes an empty
                        // region: `D`, `d0`, and `d^` do nothing there and
                        // don't fail, and `C` still starts Insert, as in
                        // Vim.
                        if from == to {
                            return Some(Region::Chars(from, from));
                        }
                        // Vim's rule for a motion that ends a line down at
                        // its start: the end goes back to the end of the
                        // line before, and from a line's start it takes
                        // whole lines.
                        if flat.is_line_start(to) && flat.line_start(from) != to {
                            let last = flat.line_start(to - 1);
                            if from <= flat.first_blank_free(from) && to != flat.len() {
                                return Some(Region::Lines(flat.line_start(from), last));
                            }
                            return Some(Region::Chars(from, to - 1));
                        }
                        Some(Region::Chars(from, to))
                    }
                }
            }
        }
    }

    fn object(&self, flat: &Flat, cursor: usize, object: Object) -> Option<Region> {
        match object.kind {
            ObjectKind::Word { big } => word_object(flat, cursor, big, object.around),
            ObjectKind::Quote(quote) => quote_object(flat, cursor, quote, object.around),
            ObjectKind::Bracket(open, close) => {
                bracket_object(flat, cursor, open, close, object.around)
            }
            ObjectKind::Para => Some(para_object(flat, cursor, object.around)),
        }
    }

    // Operators.

    #[allow(clippy::too_many_arguments)]
    fn operate(
        &mut self,
        host: &mut impl Host,
        flat: &Flat,
        cursor: usize,
        op: Op,
        region: Region,
        command: Command,
        visual: Option<Size>,
    ) {
        self.yanking = op == Op::Yank;
        match op {
            Op::Indent { out } => {
                let (first, last) = match region {
                    Region::Chars(a, b) => (flat.line_start(a), flat.line_start(b.max(a + 1) - 1)),
                    Region::Lines(first, last) => (first, last),
                };
                self.indent(host, flat, first, last, out);
                return;
            }
            Op::Case(case) => {
                let (a, b) = chars_of(flat, region);
                self.rewrite(host, flat, a, b, |text| case.apply(text));
                let flat = self.flat(host);
                self.place(host, &flat, a);
                return;
            }
            _ => {}
        }
        match region {
            Region::Chars(from, to) => {
                if to <= from {
                    if op == Op::Change {
                        host.hold();
                        self.begin_insert(host, flat.point(from), command, visual);
                    }
                    return;
                }
                let doc = host.doc();
                let fragment = doc
                    .range(flat.point(from), flat.point(to))
                    .and_then(|range| Fragment::of(doc, range));
                self.yank(host, flat.text[from..to].to_owned(), false, fragment);
                match op {
                    Op::Yank => self.place(host, flat, from),
                    _ => {
                        let (a, b) = (flat.point(from), flat.point(to));
                        host.hold();
                        host.set_selection(Selection::caret(a), false);
                        let range = host.doc().range(a, b);
                        let deleted = range.is_some_and(|range| {
                            host.edit(Edit::Delete {
                                range,
                                by: DeleteBy::Command,
                            })
                        });
                        if !deleted {
                            host.set_selection(Selection::caret(a), false);
                        }
                        match op {
                            Op::Change => self.begin_insert(host, a, command, visual),
                            _ => {
                                host.release();
                                self.settle(host);
                            }
                        }
                    }
                }
            }
            Region::Lines(first, last) => {
                let end = flat.line_end(last);
                let mut text = flat.text[first..end].to_owned();
                text.push('\n');
                let fragment = whole_blocks(host.doc(), flat, first, end);
                self.yank(host, text, true, fragment);
                match op {
                    Op::Yank => {
                        let at = match flat.line_start(cursor) == first {
                            true => cursor,
                            false => flat.first_blank_free(first),
                        };
                        self.place(host, flat, at);
                    }
                    Op::Change => {
                        let (a, b) = (flat.point(first), flat.point(end));
                        host.hold();
                        host.set_selection(Selection::caret(a), false);
                        let range = host.doc().range(a, b).filter(|range| !range.is_empty());
                        if let Some(range) = range {
                            host.edit(Edit::Delete {
                                range,
                                by: DeleteBy::Command,
                            });
                        }
                        host.set_selection(Selection::caret(a), false);
                        self.begin_insert(host, a, command, visual);
                    }
                    _ => {
                        host.hold();
                        self.failed |= !remove_lines(host, flat, first, end);
                        host.release();
                        let flat = self.flat(host);
                        let at = flat.line_start(first.min(flat.len()));
                        let at = flat.first_blank_free(at);
                        self.place(host, &flat, at);
                    }
                }
            }
        }
    }

    /// `>` and `<` on lines: a list line moves a level in or out, and a
    /// code block's line gains or loses four spaces.
    fn indent(&mut self, host: &mut impl Host, flat: &Flat, first: usize, last: usize, out: bool) {
        host.hold();
        let (a, b) = (flat.point(first), flat.point(flat.line_end(last)));
        host.set_selection(Selection::caret(a), false);
        if let Some(range) = host.doc().range(a, b) {
            host.edit(Edit::Indent { range, out });
        }
        let mut lines = vec![];
        let mut line = first;
        loop {
            lines.push(line);
            let next = flat.line_by(line, 1);
            if line >= last || next == line {
                break;
            }
            line = next;
        }
        for line in lines.into_iter().rev() {
            let span = flat.span_of(line);
            let Some(kind) = host.doc().block(span.block).map(|b| b.kind()) else {
                continue;
            };
            // A list line moved a level above. A table's tabs are its
            // cells, and an image or a divider holds no text.
            if kind.is_list() || kind.is_table() || kind.is_atom() || flat.is_empty_line(line) {
                continue;
            }
            // A code line takes spaces; any other line takes a tab, as the
            // app's own Tab gives a line that isn't a list's.
            let step = match kind.is_code() {
                true => CODE_INDENT,
                false => "\t",
            };
            let at = flat.point(line);
            let edit = match out {
                false => host.doc().range(at, at).map(|range| Edit::Insert {
                    range,
                    text: step.into(),
                    marks: MarkSet::EMPTY,
                    by: InsertBy::Rewrite,
                }),
                true => {
                    let text = &flat.text[line..flat.line_end(line)];
                    let cut = match text.starts_with('\t') {
                        true => 1,
                        false => (text.len() - text.trim_start_matches(' ').len()).min(4),
                    };
                    (cut > 0)
                        .then(|| host.doc().range(at, flat.point(line + cut)))
                        .flatten()
                        .map(|range| Edit::Delete {
                            range,
                            by: DeleteBy::Command,
                        })
                }
            };
            if let Some(edit) = edit {
                host.edit(edit);
            }
        }
        host.release();
        let flat = self.flat(host);
        self.place(host, &flat, flat.first_blank_free(first.min(flat.len())));
    }

    /// Writes `change` of the text from `from` to `to` in its place, line
    /// by line and mark by mark, so each piece keeps its marks. Returns how
    /// much longer the text grew, in bytes.
    fn rewrite(
        &mut self,
        host: &mut impl Host,
        flat: &Flat,
        from: usize,
        to: usize,
        change: impl Fn(&str) -> String,
    ) -> isize {
        self.rewrite_all(host, flat, &[(from, to)], change)
    }

    /// `rewrite` on each of `spans`, in order down the page, as one undo
    /// step.
    fn rewrite_all(
        &mut self,
        host: &mut impl Host,
        flat: &Flat,
        spans: &[(usize, usize)],
        change: impl Fn(&str) -> String,
    ) -> isize {
        let mut pieces: Vec<(Point, Point, String, MarkSet)> = vec![];
        for &(from, to) in spans {
            if from < to {
                pieces_of(host, flat, from, to, &change, &mut pieces);
            }
        }
        host.hold();
        let mut grown = 0;
        for (a, b, text, marks) in pieces.into_iter().rev() {
            let Some(range) = host.doc().range(a, b) else {
                continue;
            };
            grown += text.len() as isize - (b.offset - a.offset) as isize;
            host.set_selection(Selection::caret(a), false);
            host.edit(Edit::Insert {
                range,
                text,
                marks,
                by: InsertBy::Rewrite,
            });
        }
        host.release();
        grown
    }
}

/// The pieces of `from..to`, line by line and mark by mark, each with
/// what `change` makes of it and its marks.
fn pieces_of(
    host: &impl Host,
    flat: &Flat,
    from: usize,
    to: usize,
    change: &impl Fn(&str) -> String,
    pieces: &mut Vec<(Point, Point, String, MarkSet)>,
) {
    {
        let mut line = flat.line_start(from);
        loop {
            let (a, b) = (from.max(line), to.min(flat.line_end(line)));
            if a < b {
                let span = flat.span_of(a);
                if let Some(block) = host.doc().block(span.block) {
                    let (start, end) = ((a - span.at) as u32, (b - span.at) as u32);
                    let text = block.text();
                    let table = block.kind().is_table();
                    let mut push = |a: u32, b: u32, set: MarkSet| {
                        let at = |offset| Point {
                            block: span.block,
                            offset,
                        };
                        // A table's tabs are its cells' edges, not text:
                        // each cell's piece is changed on its own and the
                        // tabs stay as they are.
                        let mut from = a;
                        while from < b {
                            let piece = &text[from as usize..b as usize];
                            let to = match table {
                                true => piece.find('\t').map_or(b, |n| from + n as u32),
                                false => b,
                            };
                            if from < to {
                                let was = &text[from as usize..to as usize];
                                pieces.push((at(from), at(to), change(was), set));
                            }
                            from = to + u32::from(to < b);
                        }
                    };
                    let mut at = start;
                    for (run, set) in block.marks().runs() {
                        let (from, to) = (run.start.max(start), run.end.min(end));
                        if from >= to {
                            continue;
                        }
                        if from > at {
                            push(at, from, MarkSet::EMPTY);
                        }
                        push(from, to, set);
                        at = to;
                    }
                    if at < end {
                        push(at, end, MarkSet::EMPTY);
                    }
                }
            }
            let end = flat.line_end(line);
            if end >= to || end >= flat.len() {
                break;
            }
            line = end + 1;
        }
    }
}

impl Vim {
    fn yank(
        &mut self,
        host: &mut impl Host,
        text: String,
        lines: bool,
        fragment: Option<Fragment>,
    ) {
        self.store(
            host,
            Yank {
                text,
                lines,
                fragment,
                block: false,
            },
        );
    }

    /// Keeps `yank` in the register the command names. With none, `""`,
    /// `"+`, and `"*` are the clipboard, and a yank also fills `"0`; `"_`
    /// keeps nothing, and a capital letter adds to its register.
    fn store(&mut self, host: &mut impl Host, yank: Yank) {
        match self.reg {
            Some('_') => {}
            Some(c @ ('0'..='9' | 'a'..='z')) => set_register(c, yank),
            Some(c @ 'A'..='Z') => {
                let name = c.to_ascii_lowercase();
                let joined = match register(name) {
                    Some(was) => {
                        let lines = was.lines || yank.lines;
                        let mut text = was.text;
                        if lines && !text.ends_with('\n') {
                            text.push('\n');
                        }
                        text.push_str(&yank.text);
                        if lines && !text.ends_with('\n') {
                            text.push('\n');
                        }
                        Yank::plain(text, lines)
                    }
                    None => yank,
                };
                set_register(name, joined);
            }
            _ => {
                if self.yanking {
                    set_register('0', yank.clone());
                }
                host.copy(yank.text.clone());
                YANKED.with(|slot| *slot.borrow_mut() = Some(yank));
            }
        }
    }

    /// What `p` puts: the named register's text, or with none what was
    /// yanked here while the clipboard still holds it, else the
    /// clipboard's text, as lines when it ends in a new line.
    fn yanked(&self, host: &mut impl Host) -> Option<Yank> {
        match self.reg {
            Some('_') => return None,
            Some(c) if !matches!(c, '"' | '+' | '*') => {
                return register(c.to_ascii_lowercase());
            }
            _ => {}
        }
        let clip = host.clipboard()?.replace("\r\n", "\n");
        if clip.is_empty() {
            return None;
        }
        let kept = YANKED.with(|slot| slot.borrow().clone().filter(|yank| yank.text == clip));
        Some(kept.unwrap_or_else(|| Yank::plain(clip.clone(), clip.ends_with('\n'))))
    }

    /// Puts `yank` by the cursor, inside a hold the caller began.
    fn put(
        &mut self,
        host: &mut impl Host,
        flat: &Flat,
        cursor: usize,
        before: bool,
        n: usize,
        yank: Yank,
    ) {
        if yank.block {
            self.put_block(host, flat, cursor, before, n, &yank.text);
            return;
        }
        let in_table = host
            .doc()
            .block(flat.span_of(cursor).block)
            .is_some_and(|block| block.kind().is_table());
        if in_table {
            self.put_in_table(host, flat, cursor, before, n, yank);
            return;
        }
        if yank.lines {
            let body = yank.text.strip_suffix('\n').unwrap_or(&yank.text);
            let body = vec![body; n].join("\n");
            let span = flat.span_of(cursor);
            let Some(kind) = host.doc().block(span.block).map(|b| b.kind()) else {
                return;
            };
            let (start, end) = (flat.line_start(cursor), flat.line_end(cursor));
            let lands = match lines_in(kind) {
                // A code block's or a card's lines take the text as lines
                // of their own; so do a callout's, but above its title the
                // lines go above the callout.
                Inside::Own | Inside::Callout
                    if !(before && start == span.at && kind.is_callout()) =>
                {
                    let (at, text, lands) = match before {
                        true => (start, format!("{body}\n"), start),
                        false => (end, format!("\n{body}"), end + 1),
                    };
                    let point = flat.point(at);
                    host.set_selection(Selection::caret(point), false);
                    let range = host
                        .doc()
                        .range(point, point)
                        .expect("the point is on the page");
                    let edit = match lines_in(kind) {
                        Inside::Callout => Edit::PasteFragment {
                            range,
                            fragment: Fragment::plain(&text),
                        },
                        _ => Edit::Insert {
                            range,
                            text,
                            marks: MarkSet::EMPTY,
                            by: InsertBy::Paste,
                        },
                    };
                    host.edit(edit);
                    lands
                }
                _ => {
                    let lines = match (n, yank.fragment) {
                        (1, Some(fragment)) => fragment,
                        _ => Fragment::plain(&body),
                    };
                    host.set_selection(Selection::caret(flat.point(cursor)), false);
                    host.edit(Edit::PutLines {
                        at: span.block,
                        below: !before,
                        lines,
                    });
                    let flat = self.flat(host);
                    host.selection()
                        .and_then(|s| flat.at(s.head))
                        .unwrap_or(cursor)
                }
            };
            let flat = self.flat(host);
            self.place(host, &flat, flat.first_blank_free(lands.min(flat.len())));
            return;
        }
        let at = match before || flat.is_empty_line(cursor) {
            true => cursor,
            false => flat.next(cursor),
        };
        let point = flat.point(at);
        host.set_selection(Selection::caret(point), false);
        let doc = host.doc();
        let range = doc.range(point, point).expect("the point is on the page");
        let edit = match (n, yank.fragment.filter(Fragment::is_rich)) {
            (1, Some(fragment)) => Edit::PasteFragment { range, fragment },
            _ => Edit::Insert {
                range,
                text: yank.text.repeat(n),
                marks: doc.inherited_marks(point),
                by: InsertBy::Paste,
            },
        };
        host.edit(edit);
        let flat = self.flat(host);
        if let Some(end) = host.selection().and_then(|s| flat.at(s.head)) {
            self.place(host, &flat, flat.prev(end).max(at.min(flat.len())));
        }
    }

    /// Visual's `p` and `P`: the selection goes and what was yanked takes
    /// its place. `p` keeps what it replaced on the clipboard, as Vim does.
    fn put_over(&mut self, host: &mut impl Host, flat: &Flat, before: bool, n: usize) {
        let Some(yank) = self.yanked(host) else {
            return;
        };
        let Some((region, _)) = self.selected(flat, false) else {
            return;
        };
        self.end_visual();
        host.hold();
        let replaced = match region {
            Region::Chars(a, b) => {
                let text = flat.text[a..b].to_owned();
                let (pa, pb) = (flat.point(a), flat.point(b));
                host.set_selection(Selection::caret(pa), false);
                if let Some(range) = host.doc().range(pa, pb) {
                    host.edit(Edit::Delete {
                        range,
                        by: DeleteBy::Command,
                    });
                }
                let flat = self.flat(host);
                let yank = match yank.lines {
                    // Lines put into a line go in as its text.
                    true => Yank::plain(yank.text.trim_end_matches('\n').to_owned(), false),
                    false => yank,
                };
                self.put(host, &flat, a.min(flat.len()), true, n, yank);
                (text, false)
            }
            Region::Lines(first, last) => {
                let end = flat.line_end(last);
                let text = format!("{}\n", &flat.text[first..end]);
                let at_end = end >= flat.len();
                remove_lines(host, flat, first, end);
                let flat = self.flat(host);
                let yank = Yank {
                    lines: true,
                    text: match yank.lines {
                        true => yank.text,
                        false => format!("{}\n", yank.text),
                    },
                    fragment: yank.fragment.filter(|_| yank.lines),
                    block: false,
                };
                let line = flat.line_start(first.min(flat.len()));
                // The page kept one empty line for what was all of it.
                let only = flat.len() == 0;
                self.put(host, &flat, line, !at_end || only, n, yank);
                if only {
                    let flat = self.flat(host);
                    let last = flat.last_line();
                    remove_lines(host, &flat, last, flat.len());
                    let flat = self.flat(host);
                    self.place(host, &flat, 0);
                }
                (text, true)
            }
        };
        host.release();
        if !before {
            self.reg = None;
            self.yanking = false;
            self.yank(host, replaced.0, replaced.1, None);
        }
    }

    fn insert(
        &mut self,
        host: &mut impl Host,
        flat: &Flat,
        cursor: usize,
        entry: Entry,
        command: Command,
    ) {
        let at = match entry {
            Entry::Before => cursor,
            Entry::After => match cursor < flat.line_end(cursor) {
                true => flat.next(cursor),
                false => cursor,
            },
            Entry::LineStart => flat.first_blank_free(cursor),
            Entry::LineEnd => flat.line_end(cursor),
            Entry::Below | Entry::Above => {
                host.hold();
                self.open_line(host, flat, cursor, entry == Entry::Below);
                let Some(at) = host.selection().map(|s| s.head) else {
                    host.release();
                    return;
                };
                self.mode = Mode::Insert;
                self.insert_hold = true;
                self.typing = Some(Typing {
                    start: at,
                    command,
                    visual: None,
                    block: None,
                });
                return;
            }
        };
        host.hold();
        self.begin_insert(host, flat.point(at), command, None);
    }

    /// `o` and `O`. In a code block, a card, or a callout the new line is
    /// one of its own lines; elsewhere it is a block of its own, a list
    /// line beside a list line.
    fn open_line(&mut self, host: &mut impl Host, flat: &Flat, cursor: usize, below: bool) {
        let span = flat.span_of(cursor);
        let Some(block) = host.doc().block(span.block) else {
            return;
        };
        let (kind, depth) = (block.kind(), block.depth());
        // In a table the new line is a row of its own, below or above the
        // cursor's, and the caret goes in its first cell.
        if kind.is_table() {
            let at = flat.point(cursor);
            host.set_selection(Selection::caret(at), false);
            let op = match below {
                true => TableOp::RowBelow,
                false => TableOp::RowAbove,
            };
            host.edit(Edit::Table { at, op });
            return;
        }
        let (start, end) = (flat.line_start(cursor), flat.line_end(cursor));
        let at = match below {
            true => end,
            false => start,
        };
        let point = flat.point(at);
        match lines_in(kind) {
            Inside::Own => {
                host.set_selection(Selection::caret(point), false);
                host.edit(Edit::Insert {
                    range: host
                        .doc()
                        .range(point, point)
                        .expect("the point is on the page"),
                    text: "\n".into(),
                    marks: MarkSet::EMPTY,
                    by: InsertBy::Rewrite,
                });
                if !below {
                    host.set_selection(Selection::caret(point), false);
                }
                return;
            }
            // Enter inside a callout makes a line of its own; above its
            // title the line goes above the callout.
            Inside::Callout if below || start > span.at => {
                host.set_selection(Selection::caret(point), false);
                host.edit(Edit::Break {
                    range: host
                        .doc()
                        .range(point, point)
                        .expect("the point is on the page"),
                });
                if !below {
                    host.set_selection(Selection::caret(point), false);
                }
                return;
            }
            _ => {}
        }
        let kind = match kind {
            BlockKind::Bulleted | BlockKind::Numbered | BlockKind::Quote => kind,
            BlockKind::Check { .. } => BlockKind::Check { done: false },
            _ => BlockKind::Paragraph,
        };
        let depth = if kind.is_list() { depth } else { 0 };
        host.set_selection(Selection::caret(flat.point(cursor)), false);
        host.edit(Edit::PutLines {
            at: span.block,
            below,
            lines: Fragment::blank(kind, depth),
        });
    }

    /// Insert from `at`, inside the hold the command began.
    fn begin_insert(
        &mut self,
        host: &mut impl Host,
        at: Point,
        command: Command,
        visual: Option<Size>,
    ) {
        host.set_selection(Selection::caret(at), false);
        self.mode = Mode::Insert;
        self.insert_hold = true;
        self.typing = Some(Typing {
            start: at,
            command,
            visual,
            block: None,
        });
    }

    fn leave_insert(&mut self, host: &mut impl Host) {
        let typing = self.typing.take();
        self.mode = Mode::Normal;
        self.replaced.clear();
        let flat = self.flat(host);
        let head = host.selection().and_then(|s| flat.at(s.head));
        if let Some(typing) = typing {
            let text = match (flat.at(typing.start), head) {
                (Some(start), Some(head)) if head >= start => flat.text[start..head].to_owned(),
                _ => String::new(),
            };
            set_register('.', Yank::plain(text.clone(), false));
            match &typing.block {
                Some(block) => {
                    if !text.is_empty() && !text.contains('\n') {
                        self.type_on_lines(host, block, &text);
                    }
                }
                None if !self.replaying => {
                    self.last_change = Some(Change {
                        command: typing.command,
                        text: Some(text),
                        visual: typing.visual,
                    });
                }
                None => {}
            }
        }
        if std::mem::take(&mut self.insert_hold) {
            host.release();
        }
        if let Some(head) = head {
            let at = match flat.is_line_start(head) {
                true => head,
                false => flat.prev(head),
            };
            self.place(host, &flat, at);
        }
    }

    /// Replace's typing: the character under the caret gives way, or at a
    /// line's end the text grows.
    fn overwrite(&mut self, host: &mut impl Host, c: char) {
        let flat = self.flat(host);
        let Some(head) = host.selection().and_then(|s| flat.at(s.head)) else {
            return;
        };
        let end = flat.line_end(head);
        // A table's tab is a cell's edge: typing over it grows the cell,
        // as at a line's end, so the next cell stays.
        let edge = flat.grapheme(head) == "\t"
            && host
                .doc()
                .block(flat.span_of(head).block)
                .is_some_and(|block| block.kind().is_table());
        let (to, was) = match head < end && !edge {
            true => (flat.next(head), Some(flat.grapheme(head).to_owned())),
            false => (head, None),
        };
        let (a, b) = (flat.point(head), flat.point(to));
        let doc = host.doc();
        let Some(range) = doc.range(a, b) else {
            return;
        };
        let marks = match was {
            Some(_) => doc.inherited_marks(b),
            None => doc.inherited_marks(a),
        };
        if host.edit(Edit::Insert {
            range,
            text: c.to_string(),
            marks,
            by: InsertBy::Rewrite,
        }) {
            self.replaced.push(was);
        }
    }

    /// Replace's `Backspace`: the character written last gets back what was
    /// there, and before that the caret only moves back.
    fn unwrite(&mut self, host: &mut impl Host) {
        let flat = self.flat(host);
        let Some(head) = host.selection().and_then(|s| flat.at(s.head)) else {
            return;
        };
        if head <= flat.line_start(head) {
            return;
        }
        let back = flat.prev(head);
        let (a, b) = (flat.point(back), flat.point(head));
        match self.replaced.pop() {
            Some(was) => {
                let Some(range) = host.doc().range(a, b) else {
                    return;
                };
                let edit = match was {
                    Some(text) => Edit::Insert {
                        marks: host.doc().inherited_marks(b),
                        range,
                        text,
                        by: InsertBy::Rewrite,
                    },
                    None => Edit::Delete {
                        range,
                        by: DeleteBy::Command,
                    },
                };
                host.edit(edit);
                host.set_selection(Selection::caret(a), false);
            }
            None => host.set_selection(Selection::caret(a), false),
        }
    }

    /// `J` and `gJ` from the line at `line`, `times` times.
    fn join(
        &mut self,
        host: &mut impl Host,
        line: usize,
        cursor: usize,
        times: usize,
        spaces: bool,
    ) {
        host.hold();
        let mut joined = None;
        for _ in 0..times {
            let flat = self.flat(host);
            let end = flat.line_end(line);
            if end >= flat.len() {
                break;
            }
            let next = end + 1;
            let first = match spaces {
                true => flat.first_blank_free(next),
                false => next,
            };
            let ends_blank = end == line || flat.text[..end].ends_with([' ', '\t']);
            let next_empty = first == flat.line_end(next);
            let space = spaces && !(ends_blank || next_empty || flat.grapheme(first) == ")");
            let (a, b) = (flat.point(end), flat.point(first));
            host.set_selection(Selection::caret(a), false);
            let Some(range) = host.doc().range(a, b) else {
                break;
            };
            let lines = flat.text.matches('\n').count();
            let edit = match space {
                true => Edit::Insert {
                    range,
                    text: " ".into(),
                    marks: host.doc().inherited_marks(a),
                    by: InsertBy::Rewrite,
                },
                false => Edit::Delete {
                    range,
                    by: DeleteBy::Command,
                },
            };
            if !host.edit(edit) || self.flat(host).text.matches('\n').count() >= lines {
                break;
            }
            joined = Some(end);
        }
        host.release();
        let flat = self.flat(host);
        match joined {
            Some(at) => self.place(host, &flat, at),
            None => self.place(host, &flat, cursor.min(flat.len())),
        }
    }

    fn repeat(&mut self, host: &mut impl Host, count: Option<usize>) {
        let Some(change) = self.last_change.clone() else {
            return;
        };
        let command = Command {
            cmd: change.command.cmd,
            count: count.or(change.command.count),
            register: change.command.register,
        };
        // A Visual change takes as much again from the cursor.
        if let Some(size) = change.visual {
            let flat = self.flat(host);
            let Some(cursor) = host.selection().and_then(|s| flat.at(s.head)) else {
                return;
            };
            let (end, line) = match size {
                Size::Chars(n) => {
                    let mut at = cursor;
                    for _ in 1..n {
                        if flat.next(at) < flat.line_end(at) {
                            at = flat.next(at);
                        }
                    }
                    (at, false)
                }
                Size::Lines(n) => (flat.line_by(cursor, n as isize - 1), true),
            };
            self.mode = Mode::Visual { line };
            self.visual = Some((flat.point(cursor), flat.point(end)));
        }
        self.replaying = true;
        self.run(command, host);
        if matches!(self.mode, Mode::Insert | Mode::Replace) {
            if let Some(text) = change.text.filter(|text| !text.is_empty()) {
                match self.mode {
                    Mode::Replace => {
                        for c in text.chars() {
                            self.overwrite(host, c);
                        }
                    }
                    _ => {
                        if let Some(at) = host.selection().map(|s| s.head)
                            && let Some(range) = host.doc().range(at, at)
                        {
                            host.edit(Edit::Insert {
                                range,
                                text,
                                marks: host.doc().inherited_marks(at),
                                by: InsertBy::Rewrite,
                            });
                        }
                    }
                }
            }
            self.leave_insert(host);
        }
        if matches!(self.mode, Mode::Visual { .. }) {
            self.leave_visual(host);
        }
        self.replaying = false;
        if let Some(count) = count
            && let Some(change) = &mut self.last_change
        {
            change.command.count = Some(count);
        }
    }
}

/// Whether `motion` moves from where the cursor is, so staying put means
/// it couldn't go: `h` at a line's start, `j` on the last line, `w` at the
/// page's end. `t` right before its character stays put and still takes
/// it, as in Vim; a character not found is a motion with no reach.
fn relative(motion: Motion) -> bool {
    matches!(
        motion,
        Motion::Left
            | Motion::Right
            | Motion::Up
            | Motion::Down
            | Motion::NextLine
            | Motion::PrevLine
            | Motion::Word { .. }
            | Motion::Back { .. }
            | Motion::End { .. }
            | Motion::EndBack { .. }
            | Motion::ParaBack
            | Motion::ParaNext
    )
}

fn enters_insert(cmd: Cmd) -> bool {
    matches!(
        cmd,
        Cmd::Insert(_)
            | Cmd::Substitute
            | Cmd::ReplaceMode
            | Cmd::Operate(Op::Change, _)
            | Cmd::OnSelection(Op::Change)
            | Cmd::OnLines(Op::Change)
    )
}

/// Where Normal's caret goes for `at`: on a character, never past a line's
/// last one.
fn normal_spot(flat: &Flat, at: usize) -> usize {
    let at = flat.snap(at);
    match at >= flat.line_end(at) {
        true => flat.last_char(at),
        false => at,
    }
}

/// A region's characters: a line region takes its lines' text.
fn chars_of(flat: &Flat, region: Region) -> (usize, usize) {
    match region {
        Region::Chars(a, b) => (a, b),
        Region::Lines(first, last) => (first, flat.line_end(last)),
    }
}

/// `text` with each character made `ch`, as `r` makes it.
fn replaced_with(text: &str, ch: char) -> String {
    ch.to_string().repeat(text.graphemes(true).count())
}

/// How a block's own lines take Vim's line keys.
enum Inside {
    /// A code block's and a card's: lines of their own.
    Own,
    /// A callout's title and body lines.
    Callout,
    /// Every other block is one line.
    Whole,
}

fn lines_in(kind: BlockKind) -> Inside {
    match kind {
        BlockKind::Code(_) | BlockKind::Card => Inside::Own,
        BlockKind::Callout(_) => Inside::Callout,
        _ => Inside::Whole,
    }
}

/// The lines from `first` to `end` as whole blocks, with their kinds,
/// when they are whole blocks Flumen can copy so.
fn whole_blocks(doc: &Document, flat: &Flat, first: usize, end: usize) -> Option<Fragment> {
    let (start, last) = (flat.span_of(first), flat.span_of(end));
    if start.at != first || last.end() != end {
        return None;
    }
    let range = doc.range(flat.point(first), flat.point(end))?;
    if range.is_empty() {
        return None;
    }
    Fragment::of(doc, range)
}

/// Deletes the lines in `first..end` of the flat text: whole blocks go,
/// and lines inside a code block go with their line break. False when there
/// was nothing to take: a page of one empty line stays as it is, so `dd`
/// there changes nothing and makes no undo step.
fn remove_lines(host: &mut impl Host, flat: &Flat, first: usize, end: usize) -> bool {
    if flat.len() == 0
        && let [span] = flat.spans[..]
        && host
            .doc()
            .block(span.block)
            .is_some_and(|block| block.kind() == BlockKind::Paragraph && block.depth() == 0)
    {
        return false;
    }
    let touched: Vec<_> = flat
        .spans
        .iter()
        .copied()
        .filter(|span| span.at <= end && span.end() >= first)
        .collect();
    let whole = |span: &super::flat::Span| span.at >= first && span.end() <= end;
    // A page keeps one line: removing every line first adds an empty one.
    if flat.spans.iter().all(whole)
        && let Some(last) = flat.spans.last()
    {
        host.edit(Edit::PutLines {
            at: last.block,
            below: true,
            lines: Fragment::blank(BlockKind::Paragraph, 0),
        });
    }
    let mut run: Option<(BlockId, BlockId)> = None;
    let mut edits = vec![];
    for span in touched.iter().rev() {
        if whole(span) {
            run = Some(match run {
                Some((_, last)) => (span.block, last),
                None => (span.block, span.block),
            });
            continue;
        }
        if let Some((first, last)) = run.take() {
            edits.push(Edit::RemoveBlocks { first, last });
        }
        let from = first.max(span.at) - span.at;
        let to = end.min(span.end()) - span.at;
        let (from, to) = match to < span.len {
            true => (from, to + 1),
            false => (from.saturating_sub(1), to),
        };
        let point = |offset: usize| Point {
            block: span.block,
            offset: offset as u32,
        };
        if let Some(range) = host.doc().range(point(from), point(to)) {
            edits.push(Edit::Delete {
                range,
                by: DeleteBy::Command,
            });
        }
    }
    if let Some((first, last)) = run.take() {
        edits.push(Edit::RemoveBlocks { first, last });
    }
    for edit in edits {
        host.edit(edit);
    }
    true
}
