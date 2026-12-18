//! The `Ctrl+K` search over the main window: one field, and below it the
//! Spaces and tasks the store finds for what is typed, best first, or the
//! Spaces used last while the field is empty. The arrows move the
//! selection, `Enter` or a click opens a row, and `Escape` or `Ctrl+K`
//! closes it. While the field ends in a `#tag` still being typed, the tags
//! it could be take the rows' place, and `Tab`, `Enter`, or a click
//! completes it. `Shell` draws it over every page and decides what opening
//! a row does.
//!
//! It is one finder for notes and commands, drawn as the design's centred
//! dialogs: **Find notes and tasks** (`Ctrl+K`, the rail's Find) and
//! **Commands** (`Ctrl+P`), each with its title, an x, and a dimmed
//! backdrop. A `>` typed first in Find switches to Commands, which lists
//! the palette's commands for where the keys were when it opened
//! (`palette.rs`); `Backspace` in its empty field goes back to Find.

use crate::i18n::{tr, trc, tx};
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use flumen_model::{Layout, SpaceId, TagName, TaskId};
use flumen_store::{Hit, HitAt, SearchError, Snippet, Writer, query_words, tag_term, typing_tag};
use gpui::{
    Action, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, HighlightStyle,
    KeyBinding, Pixels, Point, Role, ScrollHandle, SharedString, StyledText, Window, actions,
    anchored, div, prelude::*, px,
};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::context_menu;
use crate::editor::icons::{self, Glyph, menu as glyphs};
use crate::palette::{self, Entry};
use crate::replay::probe;
use crate::report::{FocusReport, SearchRowLine, SearchSnapshot};
use crate::shell::AppLibrary;
use crate::spaces::{NoteItem, NoteMenu};
use crate::spaces::{display_title, layout_label};
use crate::text_field::{Cancelled, Edited, Submitted, TextField};
use crate::theme::Theme;

actions!(
    search,
    [
        ToggleSearch,
        SearchUp,
        SearchDown,
        SearchPageUp,
        SearchPageDown,
        CompleteTag,
        SearchBrowse
    ]
);

const CONTEXT: &str = "Search";
/// The most hits one search asks the store for.
const LIMIT: usize = 20;
/// The most notes found by another of their names.
const RECENT: usize = 8;
/// The most notes the empty field lists.
const ALL_NOTES: usize = 500;
/// The room between two rows of the list, which are the finder's 34 px.
const ROW_GAP: f32 = 1.;
/// How many rows `PageUp` and `PageDown` move the highlight.
const PAGE: isize = 8;

/// **Browse...** at the field's right end opens the open dialog, as the
/// **Browse files...** row and `Ctrl+O` do. Ctrl+O, read from the keymap.
const BROWSE: &[crate::key_sheet::Way] = &[crate::key_sheet::Way::Bound(
    crate::key_sheet::boxed::<SearchBrowse>,
    crate::key_sheet::SEARCH,
)];

/// `Ctrl+K` toggles the search wherever the keys are in the main window.
/// The companion's windows stop it at their roots, as they stop `Navigate`.
pub fn bind_keys(cx: &mut impl crate::keys::Bind) {
    cx.bind_keys([
        KeyBinding::new("ctrl-k", ToggleSearch, None),
        KeyBinding::new("up", SearchUp, Some(CONTEXT)),
        KeyBinding::new("down", SearchDown, Some(CONTEXT)),
        KeyBinding::new("pageup", SearchPageUp, Some(CONTEXT)),
        KeyBinding::new("pagedown", SearchPageDown, Some(CONTEXT)),
        KeyBinding::new("tab", CompleteTag, Some(CONTEXT)),
        KeyBinding::new("shift-tab", SearchUp, Some(CONTEXT)),
        // **Browse files...** from anywhere in the list, however long it is.
        KeyBinding::new("ctrl-o", SearchBrowse, Some(CONTEXT)),
    ]);
}

/// What a row opens.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Space {
        space: SpaceId,
        at: HitAt,
    },
    Task(TaskId),
    /// **Browse files...**, near the list's end: the open dialog.
    Browse,
    /// **Open a folder...**: the folder dialog.
    BrowseFolder,
    /// **Commands**, the list's last row: the finder switches to them.
    Commands,
}

pub enum SearchEvent {
    /// `Escape` or a press outside: the keys go back to what had them.
    Dismissed,
    /// A row was opened, with the query its hit answered.
    Open(Target, String),
    /// A command was picked: run it where the keys were.
    Run(Box<dyn Action>),
}

/// The searches the field sent and the answer the list shows. Each edit
/// asks with the next number, and only the answer to the last one asked is
/// kept, so a slow reply to an older text never replaces a newer one.
#[derive(Default)]
struct Searches {
    asked: u64,
    /// The number of the search `shown` answers.
    answered: u64,
    shown: Shown,
}

#[derive(Default, Clone, PartialEq, Debug)]
enum Shown {
    /// The field is empty, or no answer has come for what it holds yet.
    #[default]
    Recent,
    Hits {
        query: String,
        hits: Vec<Hit>,
    },
    Failed {
        query: String,
        reason: String,
    },
    /// The query filters by a tag that no tag is.
    UnknownTag {
        query: String,
        name: String,
    },
}

impl Shown {
    /// The query the list answers, `None` for the recent Spaces.
    fn query(&self) -> Option<&str> {
        match self {
            Shown::Recent => None,
            Shown::Hits { query, .. }
            | Shown::Failed { query, .. }
            | Shown::UnknownTag { query, .. } => Some(query),
        }
    }
}

/// The tag suggestions over the rows. They show while the field ends in a
/// `#tag` still being typed that some tag could be.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Suggest {
    Open {
        selected: usize,
    },
    /// `Escape` closed them until the next edit.
    Closed,
}

impl Searches {
    /// Numbers a search for `text`. `None` when the field is empty, which
    /// lists the recent Spaces at once and needs no search.
    fn ask(&mut self, text: &str) -> Option<u64> {
        self.asked += 1;
        if text.trim().is_empty() {
            self.shown = Shown::Recent;
            self.answered = self.asked;
            return None;
        }
        Some(self.asked)
    }

    /// Whether the list still answers older text than the field holds.
    fn waiting(&self) -> bool {
        self.answered != self.asked
    }

    /// Shows the reply to search `seq`, unless a newer one was asked since.
    /// Says whether it shows.
    fn answer(&mut self, seq: u64, query: String, reply: Result<Vec<Hit>, SearchError>) -> bool {
        if seq != self.asked {
            return false;
        }
        self.answered = seq;
        self.shown = match reply {
            Ok(hits) => Shown::Hits { query, hits },
            Err(SearchError::Failed { reason }) => Shown::Failed { query, reason },
            Err(SearchError::UnknownTag { name }) => Shown::UnknownTag { query, name },
            Err(SearchError::Stopped) => Shown::Failed {
                query,
                reason: tr("the storage thread stopped").into(),
            },
        };
        true
    }
}

/// An answer that arrived and waits for the frame that draws it, for
/// `search-latency-ms`.
struct Undrawn {
    query: String,
    typed: Instant,
    replied: Duration,
}

pub struct SearchOverlay {
    library: Entity<AppLibrary>,
    store: Writer,
    field: Entity<TextField>,
    searches: Searches,
    /// The notes one of whose other names holds every word of the shown
    /// answer's query, each with that name, found once as the answer came.
    called: Vec<(SpaceId, SharedString)>,
    undrawn: Option<Undrawn>,
    selected: usize,
    scroll: ScrollHandle,
    suggest: Suggest,
    tag_scroll: ScrollHandle,
    /// What had the keys before the search opened.
    restore: Option<FocusHandle>,
    /// `Enter` came while the newest search was still out, so its answer
    /// opens its first row instead of the list an older text left.
    open_on_answer: bool,
    /// The commands that apply where the keys were when it opened, read
    /// from that dispatch path before the finder took the keys.
    entries: Rc<Vec<Entry>>,
    /// Whether it lists the commands: the **Commands** dialog.
    commands: bool,
    /// The note whose `...` was pressed, and where: its menu shows there.
    more: Option<(SpaceId, Point<Pixels>)>,
}

impl EventEmitter<SearchEvent> for SearchOverlay {}

impl SearchOverlay {
    /// The search with its field focused, which gives the keys back to
    /// `restore` when it is dismissed.
    pub fn new(
        library: Entity<AppLibrary>,
        store: Writer,
        restore: Option<FocusHandle>,
        entries: Vec<Entry>,
        commands: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| TextField::new(tx("Type to search"), cx).in_bar(15., 22.));
        cx.subscribe(&field, |search, field, Edited(text), cx| {
            search.suggest = Suggest::Open { selected: 0 };
            search.more = None;
            if search.commands {
                // The commands are listed from what it holds: no search.
                search.show_answer(cx);
            } else if let Some(rest) = text.strip_prefix('>') {
                // A `>` first switches Find to the commands.
                let rest = rest.trim_start().to_owned();
                search.commands = true;
                field.update(cx, |field, cx| field.set_text(&rest, cx));
                search.show_answer(cx);
            } else {
                search.ask(text.to_string(), cx);
            }
        })
        .detach();
        cx.subscribe_in(
            &field,
            window,
            |search, field, _: &Submitted, window, cx| {
                // The field blurs itself on Enter, so the keys go back to it
                // unless a row opens now.
                let opened = match search.in_commands(cx) {
                    true => search.run_selected(cx),
                    false => !search.complete_tag(None, cx) && search.submit(cx),
                };
                if !opened {
                    window.focus(&field.focus_handle(cx), cx);
                }
            },
        )
        .detach();
        cx.subscribe_in(
            &field,
            window,
            |search, field, _: &Cancelled, window, cx| {
                if search.more.take().is_some() {
                    window.focus(&field.focus_handle(cx), cx);
                    cx.notify();
                } else if search.suggestions(cx).is_empty() {
                    cx.emit(SearchEvent::Dismissed)
                } else {
                    search.suggest = Suggest::Closed;
                    window.focus(&field.focus_handle(cx), cx);
                    cx.notify();
                }
            },
        )
        .detach();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        window.focus(&field.focus_handle(cx), cx);
        SearchOverlay {
            library,
            store,
            field,
            searches: Searches::default(),
            called: vec![],
            undrawn: None,
            selected: 0,
            scroll: ScrollHandle::new(),
            suggest: Suggest::Open { selected: 0 },
            tag_scroll: ScrollHandle::new(),
            restore,
            open_on_answer: false,
            entries: Rc::new(entries),
            commands,
            more: None,
        }
    }

    /// Whether it lists the commands, the **Commands** dialog.
    pub fn in_commands(&self, _cx: &App) -> bool {
        self.commands
    }

    /// What is typed, while it lists the commands.
    fn command_query<'a>(&self, cx: &'a App) -> Option<&'a str> {
        self.commands.then(|| self.query(cx).trim())
    }

    /// The commands listed for what is typed after the `>`, by their place
    /// in `entries`, the ones run last first.
    fn commands(&self, cx: &App) -> Vec<usize> {
        match self.command_query(cx) {
            Some(query) => palette::listed_now(&self.entries, query, cx),
            None => vec![],
        }
    }

    /// `Ctrl+P` and `Ctrl+K` while it is open: the commands or the notes,
    /// with the field empty and the keys in it.
    pub fn set_mode(&mut self, commands: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.switch(commands, cx);
        window.focus(&self.field.focus_handle(cx), cx);
    }

    /// The commands or the notes, with the field empty.
    fn switch(&mut self, commands: bool, cx: &mut Context<Self>) {
        self.commands = commands;
        self.more = None;
        self.field.update(cx, |field, cx| field.set_text("", cx));
        self.suggest = Suggest::Open { selected: 0 };
        match commands {
            true => self.show_answer(cx),
            false => self.ask(String::new(), cx),
        }
    }

    /// Runs the selected command where the keys were, and keeps it as the
    /// one run last. Says whether there was one.
    fn run_selected(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(ix) = self.commands(cx).get(self.selected).copied() else {
            return false;
        };
        self.run(ix, cx);
        true
    }

    fn run(&self, ix: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get(ix) else {
            return;
        };
        palette::remember(&entry.name, cx);
        cx.emit(SearchEvent::Run(entry.action.boxed_clone()));
    }

    /// What had the keys before the search opened.
    pub fn restore(&self) -> Option<FocusHandle> {
        self.restore.clone()
    }

    fn query<'a>(&self, cx: &'a App) -> &'a str {
        self.field.read(cx).text()
    }

    /// The field's text up to the caret, where the `#tag` being typed ends:
    /// a tag typed in the middle of the query is suggested for too.
    fn before_caret<'a>(&self, cx: &'a App) -> &'a str {
        let field = self.field.read(cx);
        let text = field.text();
        text.get(..field.caret()).unwrap_or(text)
    }

    /// Sends a search for the field's new text. Its reply comes back on the
    /// storage thread's channel, so the UI thread never waits for it.
    fn ask(&mut self, text: String, cx: &mut Context<Self>) {
        let typed = Instant::now();
        let Some(seq) = self.searches.ask(&text) else {
            self.show_answer(cx);
            return;
        };
        let reply = self.store.search(&text, LIMIT);
        cx.spawn(async move |search, cx| {
            let reply = reply.await;
            let _ = search.update(cx, |search, cx| {
                if search.searches.answer(seq, text.clone(), reply) {
                    search.called = called_for(search.library.read(cx), &text);
                    search.undrawn = Some(Undrawn {
                        query: text,
                        typed,
                        replied: typed.elapsed(),
                    });
                    search.show_answer(cx);
                    if std::mem::take(&mut search.open_on_answer)
                        && let Some(row) = search.rows(cx).first()
                    {
                        search.open(row.target, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn show_answer(&mut self, cx: &mut Context<Self>) {
        self.selected = 0;
        self.scroll.scroll_to_item(0);
        cx.notify();
    }

    /// Opens the selected row, or, while the newest search is out, the
    /// first row of its answer when it comes. Says whether a row opened now.
    fn submit(&mut self, cx: &mut Context<Self>) -> bool {
        if self.searches.waiting() {
            self.open_on_answer = true;
            return false;
        }
        match self.listed(cx).get(self.selected) {
            Some(row) => {
                self.open(row.target, cx);
                true
            }
            None => false,
        }
    }

    /// Opens `target` with the words of the query its hit answered, which
    /// say where in the Space to land. Tags say nothing about that.
    fn open(&mut self, target: Target, cx: &mut Context<Self>) {
        if target == Target::Commands {
            self.switch(true, cx);
            return;
        }
        let query = match &self.searches.shown {
            Shown::Hits { query, .. } => query_words(query),
            _ => String::new(),
        };
        cx.emit(SearchEvent::Open(target, query));
    }

    /// The tags the `#tag` being typed at the caret could be, unless
    /// `Escape` closed them since the last edit.
    fn suggestions(&self, cx: &App) -> Vec<TagName> {
        if self.suggest == Suggest::Closed || self.in_commands(cx) {
            return vec![];
        }
        let Some(typing) = typing_tag(self.before_caret(cx)) else {
            return vec![];
        };
        let library = self.library.read(cx);
        suggested(library.tags().map(|tag| tag.name()), &typing.typed)
            .into_iter()
            .cloned()
            .collect()
    }

    /// Replaces the `#tag` being typed with the suggestion at `pick`, or the
    /// selected one, written as the query writes it with a space after,
    /// and searches for the new text. The rest of the word the caret is in
    /// goes with it, the text after that stays, and the caret lands after
    /// the tag. Says whether there was one to take.
    fn complete_tag(&mut self, pick: Option<usize>, cx: &mut Context<Self>) -> bool {
        let suggestions = self.suggestions(cx);
        let Suggest::Open { selected } = self.suggest else {
            return false;
        };
        let (Some(name), Some(typing)) = (
            suggestions.get(pick.unwrap_or(selected)),
            typing_tag(self.before_caret(cx)),
        ) else {
            return false;
        };
        let (query, caret) = (self.query(cx), self.before_caret(cx).len());
        let after = query[caret..].trim_start_matches(|c: char| !c.is_whitespace());
        let head = format!("{}{}", &query[..typing.start], tag_term(name));
        let text = format!("{head}{}", after.trim_start());
        let at = head.len();
        self.field
            .update(cx, |field, cx| field.set_text_at(&text, at, cx));
        self.suggest = Suggest::Open { selected: 0 };
        self.ask(text, cx);
        true
    }

    /// Moves the selection in the suggestions while they show, or else in
    /// the rows.
    fn move_selection(&mut self, by: isize, cx: &mut Context<Self>) {
        let step = |at: usize, count: usize| {
            (at as isize + by).clamp(0, count.saturating_sub(1) as isize) as usize
        };
        let suggestions = self.suggestions(cx).len();
        match self.suggest {
            Suggest::Open { selected } if suggestions > 0 => {
                let selected = step(selected, suggestions);
                self.suggest = Suggest::Open { selected };
                self.tag_scroll.scroll_to_item(selected);
            }
            _ if self.in_commands(cx) => {
                self.selected = step(self.selected, self.commands(cx).len());
                self.scroll.scroll_to_item(self.selected);
            }
            _ => {
                self.selected = step(self.selected, self.listed(cx).len());
                self.scroll.scroll_to_item(self.selected);
            }
        }
        cx.notify();
    }

    /// The rows the list shows, then **Browse files...**, **Open a
    /// folder...** while something is typed, and **Commands**.
    fn listed(&self, cx: &App) -> Vec<Row> {
        let mut rows = self.rows(cx);
        let typed = self.searches.shown != Shown::Recent;
        if typed {
            rows.extend(browse_rows());
        }
        rows.push(Row {
            kind: Kind::Commands,
            target: Target::Commands,
            id: "commands".into(),
            title: Marked::plain(tr("Commands").into()),
            detail: Marked::plain(SharedString::default()),
            snippet: None,
        });
        rows
    }
}

/// **Browse files...** and **Open a folder...**, after what a search found.
fn browse_rows() -> [Row; 2] {
    [
        Row {
            kind: Kind::Browse,
            target: Target::Browse,
            id: "browse".into(),
            title: Marked::plain(tr("Browse files\u{2026}").into()),
            detail: Marked::plain(
                tr("A PDF, an image, a Markdown, text, or JSON Canvas file, or flashcards").into(),
            ),
            snippet: None,
        },
        Row {
            kind: Kind::Folder,
            target: Target::BrowseFolder,
            id: "browse-folder".into(),
            title: Marked::plain(tr("Open a folder\u{2026}").into()),
            detail: Marked::plain(tr("A folder of Markdown notes").into()),
            snippet: None,
        },
    ]
}

impl SearchOverlay {
    /// The rows the list shows now, read from the library so a Space
    /// trashed or a task deleted since the search shows no row.
    fn rows(&self, cx: &App) -> Vec<Row> {
        let library = self.library.read(cx);
        match &self.searches.shown {
            // Every note, the one used last first, then the open tasks.
            Shown::Recent => library
                .recent(ALL_NOTES)
                .into_iter()
                .map(|space| Row {
                    kind: Kind::of_space(space.id(), space.layout()),
                    target: Target::Space {
                        space: space.id(),
                        at: HitAt::Title,
                    },
                    id: space.id().to_string(),
                    title: Marked::plain(display_title(space)),
                    detail: Marked::plain(layout_label(space.layout()).into()),
                    snippet: None,
                })
                .chain(
                    library
                        .tasks_open()
                        .into_iter()
                        .filter(|task| task.is_live())
                        .map(|task| Row {
                            kind: Kind::Task { done: false },
                            target: Target::Task(task.id()),
                            id: task.id().to_string(),
                            title: Marked::plain(task.display_title().trim().to_owned().into()),
                            detail: Marked::plain(tr("Task").into()),
                            snippet: None,
                        }),
                )
                .collect(),
            Shown::Failed { .. } | Shown::UnknownTag { .. } => vec![],
            Shown::Hits { hits, .. } => {
                // The file's index holds titles and text, so a note found by
                // one of its other names comes from the library, first: found
                // once as the answer came, so a frame reads no names.
                let called: Vec<Row> = self
                    .called
                    .iter()
                    .filter_map(|(id, name)| {
                        let space = library
                            .space(*id)
                            .filter(|space| space.is_active() && !space.is_inbox())?;
                        Some((space, name))
                    })
                    .filter(|(space, _)| {
                        !hits.iter().any(|hit| {
                            matches!(hit, Hit::Space { space: found, at: HitAt::Title, .. } if *found == space.id())
                        })
                    })
                    .map(|(space, name)| Row {
                                kind: Kind::of_space(space.id(), space.layout()),
                                target: Target::Space {
                                    space: space.id(),
                                    at: HitAt::Title,
                                },
                                id: space.id().to_string(),
                                title: Marked::plain(display_title(space)),
                                detail: Marked::plain(trf!("Also called {name}", name = name).into()),
                                snippet: None,
                    })
                    .collect();
                let mut rows = called;
                rows.extend(hits.iter().filter_map(|hit| match hit {
                    Hit::Space { space, at, snippet } => {
                        // The Inbox's text stays in the file until M19 moves it
                        // into scratch notes, and no search shows it.
                        let space = library
                            .space(*space)
                            .filter(|space| space.is_active() && !space.is_inbox())?;
                        let title = display_title(space);
                        let kind = Kind::of_space(space.id(), space.layout());
                        let (title, detail) = match at {
                            HitAt::Title => (
                                Marked::found(title, snippet),
                                Marked::plain(layout_label(space.layout()).into()),
                            ),
                            HitAt::Block(_) | HitAt::Page(_) => {
                                (Marked::plain(title), Marked::snippet(snippet))
                            }
                        };
                        Some(Row {
                            kind,
                            target: Target::Space {
                                space: space.id(),
                                at: *at,
                            },
                            id: space.id().to_string(),
                            title,
                            detail,
                            snippet: Some(snippet.clone()),
                        })
                    }
                    Hit::Task { task, snippet } => {
                        let task = library.task(*task).filter(|task| task.is_live())?;
                        let title: SharedString = task.display_title().trim().to_owned().into();
                        Some(Row {
                            kind: Kind::Task {
                                done: task.is_done(),
                            },
                            target: Target::Task(task.id()),
                            id: task.id().to_string(),
                            title: Marked::found(title, snippet),
                            detail: Marked::plain(
                                if task.is_done() {
                                    tr("Task \u{b7} Done")
                                } else {
                                    tr("Task")
                                }
                                .into(),
                            ),
                            snippet: Some(snippet.clone()),
                        })
                    }
                }));
                // A note found by another name and in its text shows once.
                let mut seen = std::collections::HashSet::new();
                rows.retain(|row| seen.insert(row.id.clone()));
                rows
            }
        }
    }

    /// What the list says in place of rows, when it lists none.
    fn empty_text(&self) -> String {
        match &self.searches.shown {
            Shown::Recent => tr("No notes yet.").into(),
            Shown::Hits { query, .. } => {
                trf!(
                    "Nothing matches \u{201c}{query}\u{201d}.",
                    query = query.trim()
                )
            }
            Shown::Failed { reason, .. } => trf!("Search failed: {reason}", reason = reason),
            Shown::UnknownTag { name, .. } => {
                trf!("No tag is named \u{201c}{name}\u{201d}.", name = name)
            }
        }
    }

    /// Reports the frame: the suggestions, or else the rows or what the
    /// list says in their place.
    fn observe(&self, rows: &[Row], empty: Option<&str>, tags: &Tags, cx: &mut App) {
        if !cx.has_global::<FocusReport>() {
            return;
        }
        // The commands' field reads with the `>` that names them.
        let query = match self.commands {
            true => format!(">{}", self.query(cx)),
            false => self.query(cx).to_owned(),
        };
        let snapshot = SearchSnapshot {
            open: true,
            query,
            shows: self.searches.shown.query().map(str::to_owned),
            selected: (!rows.is_empty()).then_some(self.selected),
            tags: tags
                .names
                .iter()
                .map(|name| name.as_str().to_owned())
                .collect(),
            tag_selected: (!tags.names.is_empty()).then_some(tags.selected),
            rows: rows
                .iter()
                .map(|row| SearchRowLine {
                    kind: row.kind.key(),
                    id: row.id.clone(),
                    title: row.title.text.to_string(),
                    at: match (row.target, &row.snippet) {
                        (_, None) => "-".into(),
                        (
                            Target::Space {
                                at: HitAt::Block(block),
                                ..
                            },
                            _,
                        ) => format!("block:{block}"),
                        (
                            Target::Space {
                                at: HitAt::Page(page),
                                ..
                            },
                            _,
                        ) => format!("page:{page}"),
                        _ => "title".into(),
                    },
                    snippet: row.snippet.as_ref().map(marked_text),
                })
                .collect(),
            empty: empty.map(str::to_owned),
        };
        FocusReport::observe_search(cx, snapshot);
    }

    /// Times the answer this frame draws, to the start of the next frame.
    fn time_answer(&mut self, window: &mut Window, cx: &App) {
        let Some(undrawn) = self.undrawn.take() else {
            return;
        };
        if !cx.has_global::<FocusReport>() {
            return;
        }
        window.on_next_frame(move |_, cx| {
            FocusReport::search_latency(
                cx,
                undrawn.query,
                undrawn.typed.elapsed(),
                undrawn.replied,
            );
        });
    }
}

/// The suggestions one frame draws, and the one `Enter` takes.
struct Tags {
    names: Vec<TagName>,
    selected: usize,
}

/// What a screen reader hears when the finder switches between notes and
/// commands: a polite status that names the list.
fn mode_status(commands: bool) -> impl IntoElement {
    div()
        .id("finder-mode")
        .role(Role::Status)
        .aria_label(match commands {
            true => tr("Commands"),
            false => tr("Notes and tasks"),
        })
        .a11y_synthetic_children(|tree| tree.parent_node().set_live(gpui::accesskit::Live::Polite))
        .absolute()
        .size_0()
}

fn suggested<'a>(tags: impl Iterator<Item = &'a TagName>, typed: &str) -> Vec<&'a TagName> {
    let typed = typed.to_lowercase();
    let (mut starts, holds): (Vec<_>, Vec<_>) = tags
        .map(|name| (name, name.as_str().to_lowercase()))
        .filter(|(_, key)| key.contains(&typed))
        .partition(|(_, key)| key.starts_with(&typed));
    starts.extend(holds);
    starts.into_iter().map(|(name, _)| name).collect()
}

/// A suggestion with the part `typed` matched marked, where lower case
/// keeps the name's byte offsets.
fn tag_marked(name: &TagName, typed: &str) -> Marked {
    let name = name.as_str();
    let (key, typed) = (name.to_lowercase(), typed.to_lowercase());
    let matched = match key.find(&typed) {
        Some(at) if key.len() == name.len() && !typed.is_empty() => {
            std::iter::once(at..at + typed.len()).collect()
        }
        _ => vec![],
    };
    Marked {
        text: name.to_owned().into(),
        matched,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Pages,
    Canvas,
    Pdf,
    Task { done: bool },
    Browse,
    Folder,
    Commands,
}

impl Kind {
    fn of_space(_space: SpaceId, layout: Layout) -> Kind {
        match layout {
            Layout::Pages => Kind::Pages,
            Layout::Canvas => Kind::Canvas,
            Layout::Pdf => Kind::Pdf,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Kind::Pages => "pages",
            Kind::Canvas => "canvas",
            Kind::Pdf => "pdf",
            Kind::Task { .. } => "task",
            Kind::Browse => "browse",
            Kind::Folder => "folder",
            Kind::Commands => "commands",
        }
    }

    /// The design's icon for the row: the note's type, a task's check box,
    /// a folder, or the magnifier for **Commands**.
    fn icon(self) -> Glyph {
        match self {
            Kind::Pages => glyphs::PAGE,
            Kind::Canvas => glyphs::SPACE,
            Kind::Pdf => glyphs::PDF,
            Kind::Task { .. } => glyphs::TASKS,
            Kind::Browse => icons::OPEN,
            Kind::Folder => glyphs::FOLDER,
            Kind::Commands => glyphs::SEARCH,
        }
    }

    /// A note's row: 35 px, with a `...`.
    fn note(self) -> bool {
        matches!(self, Kind::Pages | Kind::Canvas | Kind::Pdf)
    }
}

struct Row {
    kind: Kind,
    target: Target,
    id: String,
    title: Marked,
    detail: Marked,
    /// The hit's snippet, `None` for a recent Space.
    snippet: Option<Snippet>,
}

/// One line of a row, with the byte ranges that matched the query.
struct Marked {
    text: SharedString,
    matched: Vec<Range<usize>>,
}

impl Marked {
    fn plain(text: SharedString) -> Marked {
        Marked {
            text,
            matched: vec![],
        }
    }

    fn snippet(snippet: &Snippet) -> Marked {
        let mut text = String::new();
        let mut matched = vec![];
        for run in snippet.runs() {
            let start = text.len();
            text.push_str(run.text());
            if run.matched() {
                matched.push(start..text.len());
            }
        }
        Marked {
            text: text.into(),
            matched,
        }
    }

    /// `text` with each matched run of `snippet`, which was cut from it,
    /// marked where it is found, in order.
    fn found(text: SharedString, snippet: &Snippet) -> Marked {
        let mut matched = vec![];
        let mut from = 0;
        for run in snippet.runs().iter().filter(|run| run.matched()) {
            if let Some(at) = text[from..].find(run.text()) {
                let start = from + at;
                from = start + run.text().len();
                matched.push(start..from);
            }
        }
        Marked { text, matched }
    }

    fn render(self, highlight: HighlightStyle) -> StyledText {
        StyledText::new(self.text)
            .with_highlights(self.matched.into_iter().map(|range| (range, highlight)))
    }
}

/// A snippet as the report prints it, with each matched run in brackets.
fn marked_text(snippet: &Snippet) -> String {
    snippet
        .runs()
        .iter()
        .map(|run| match run.matched() {
            true => format!("[{}]", run.text()),
            false => run.text().to_owned(),
        })
        .collect()
}

/// The byte offset of the first word of `text` that begins with a word of
/// `query`, without regard to case or diacritics, as the store matches
/// them. Words are runs of letters and digits.
/// The notes one of whose other names holds every word of `query`, with
/// that name, the one used last first; none for a `#tag` query.
fn called_for(library: &AppLibrary, query: &str) -> Vec<(SpaceId, SharedString)> {
    if query.contains('#') {
        return vec![];
    }
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    library
        .notes_called(query)
        .into_iter()
        .take(RECENT)
        .map(|space| {
            let name = space
                .names()
                .iter()
                .find(|name| {
                    let name = name.as_str().to_lowercase();
                    words.iter().all(|word| name.contains(word.as_str()))
                })
                .map_or("", |name| name.as_str());
            (space.id(), SharedString::from(name.to_owned()))
        })
        .collect()
}

pub fn first_match(text: &str, query: &str) -> Option<usize> {
    let wanted: Vec<String> = words(query).map(|(_, word)| fold(word)).collect();
    words(text)
        .find(|(_, word)| {
            let word = fold(word);
            wanted.iter().any(|want| word.starts_with(want.as_str()))
        })
        .map(|(at, _)| at)
}

fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut chars = text.char_indices().peekable();
    std::iter::from_fn(move || {
        let (start, _) = chars.find(|(_, c)| c.is_alphanumeric())?;
        let mut end = text.len();
        while let Some(&(at, c)) = chars.peek() {
            if !c.is_alphanumeric() && !is_combining_mark(c) {
                end = at;
                break;
            }
            chars.next();
        }
        Some((start, &text[start..end]))
    })
}

fn fold(word: &str) -> String {
    word.nfd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .collect()
}

impl Render for SearchOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let names = self.suggestions(cx);
        if let Suggest::Open { selected } = &mut self.suggest {
            *selected = (*selected).min(names.len().saturating_sub(1));
        }
        let tags = Tags {
            selected: match self.suggest {
                Suggest::Open { selected } => selected,
                Suggest::Closed => 0,
            },
            names,
        };
        let commands = self.commands;
        let rows = if tags.names.is_empty() && !commands {
            self.listed(cx)
        } else {
            vec![]
        };
        let listed_commands = self.commands(cx);
        self.selected = match commands {
            true => self.selected.min(listed_commands.len().saturating_sub(1)),
            false => self.selected.min(rows.len().saturating_sub(1)),
        };
        // Browse files..., Open a folder... and Commands always end the
        // list, so it says why it holds nothing else.
        let found = rows.iter().any(|row| {
            !matches!(
                row.target,
                Target::Browse | Target::BrowseFolder | Target::Commands
            )
        });
        let empty = match commands {
            true => listed_commands
                .is_empty()
                .then(|| tr("No command has that name here").to_owned()),
            false => (!found && tags.names.is_empty()).then(|| self.empty_text()),
        };
        self.observe(&rows, empty.as_deref(), &tags, cx);
        self.time_answer(window, cx);
        let highlight = HighlightStyle {
            color: Some(theme.text),
            font_weight: Some(FontWeight::SEMIBOLD),
            background_color: Some(theme.selection),
            ..Default::default()
        };
        let viewport = window.viewport_size();
        // The dialog opens 100 px down and keeps 40 px under it; its title,
        // field and paddings take 160 px of that.
        let list_height = (viewport.height - px(300.)).max(px(120.));
        // A replay waits on this to read the answer to the text it typed:
        // it paints, numbered by the field's length in characters, once
        // the list answers what the field holds.
        let answered = (!self.searches.waiting()).then(|| self.query(cx).chars().count());
        let (hover, ink, ink_3) = (theme.hover, theme.ink, theme.ink_3);
        let transparent = gpui::transparent_black();
        let more_open = self.more.map(|(space, _)| space);
        // The note open in front is semibold, as the notes bar marks it.
        let shown = self.library.read(cx).ui().open_space();
        // A note's folder, at its row's right end as in the design.
        let paths: Vec<Option<SharedString>> = {
            let library = self.library.read(cx);
            rows.iter()
                .map(|row| match row.target {
                    Target::Space {
                        space,
                        at: HitAt::Title,
                    } if row.kind.note() => library
                        .space(space)
                        .and_then(|space| space.folder())
                        .map(|folder| library.folder_path(folder).into()),
                    _ => None,
                })
                .collect()
        };
        let rows = rows
            .into_iter()
            .zip(paths)
            .enumerate()
            .map(|(k, (row, path))| {
                let target = row.target;
                let on = k == self.selected;
                let space = match target {
                    Target::Space { space, .. } if row.kind.note() => Some(space),
                    _ => None,
                };
                // A hit in a note's text says where, on a second line.
                let snippet = row.snippet.is_some()
                    && matches!(
                        target,
                        Target::Space {
                            at: HitAt::Block(_) | HitAt::Page(_),
                            ..
                        }
                    );
                let tip = match target {
                    Target::Browse | Target::BrowseFolder => Some(row.detail.text.clone()),
                    _ => None,
                };
                let name = row.title.text.clone();
                let front = space.is_some() && space == shown;
                let title_line = div()
                    .min_w_0()
                    .truncate()
                    .child(row.title.render(highlight));
                let words: gpui::AnyElement = match snippet {
                    true => div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(title_line)
                        .child(
                            div()
                                .text_size(px(crate::ui::TEXT_SM))
                                .line_height(px(16.))
                                .font_weight(crate::ui::REGULAR)
                                .text_color(ink_3)
                                .truncate()
                                .child(row.detail.render(highlight)),
                        )
                        .into_any_element(),
                    false => title_line.flex_1().into_any_element(),
                };
                let path = path.map(|path| {
                    div()
                        .flex_none()
                        .max_w(px(180.))
                        .truncate()
                        .font_weight(crate::ui::REGULAR)
                        .text_size(px(crate::ui::TEXT_SM))
                        .text_color(ink_3)
                        .child(path)
                });
                // The row's `...`: on the current row and while its menu is
                // open, as the notes bar's, and never at rest.
                let more = space.map(|space| {
                    let open = more_open == Some(space);
                    div()
                        .id(("search-more", k))
                        .role(Role::Button)
                        .aria_label(trf!("Options for {name}", name = name))
                        .relative()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(crate::ui::H))
                        .rounded(px(crate::ui::R2))
                        .text_color(if on || open { ink_3 } else { transparent })
                        .when(open, |b| b.bg(theme.press))
                        .hover(move |s| s.bg(hover).text_color(ink))
                        .child(crate::ui::glyph(glyphs::MORE, crate::ui::ICON))
                        .child(probe("search-more", k))
                        .cursor_pointer()
                        .on_click(cx.listener(move |search, event: &gpui::ClickEvent, _, cx| {
                            cx.stop_propagation();
                            search.more = match search.more {
                                Some((open, _)) if open == space => None,
                                _ => Some((space, event.position())),
                            };
                            cx.notify();
                        }))
                });
                let line = div()
                    .id(("search-row", k))
                    .role(Role::ListBoxOption)
                    .aria_label(name.clone())
                    .aria_selected(on);
                context_menu::finder_row(line, row.kind.icon(), on, &theme)
                    .when(snippet, |row| row.py(px(4.)))
                    .when(space.is_some(), |row| row.pr(px(3.)))
                    .when(front, |row| row.font_weight(crate::ui::SEMIBOLD))
                    .child(probe("search-row", k))
                    .child(words)
                    .children(path)
                    .children(more)
                    .when_some(tip, |row, tip| {
                        row.tooltip(move |_, cx| {
                            cx.new(|_| crate::settings::SettingTip(tip.clone())).into()
                        })
                    })
                    .on_mouse_move(cx.listener(move |search, _, _, cx| {
                        if search.selected != k {
                            search.selected = k;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |search, _, _, cx| search.open(target, cx)))
            })
            .collect::<Vec<_>>();
        // The palette's commands, each after its chevron, as the design's.
        let command_rows = listed_commands
            .iter()
            .enumerate()
            .filter_map(|(k, ix)| Some((k, *ix, self.entries.get(*ix)?)))
            .map(|(k, ix, entry)| {
                let label = match &entry.keys {
                    Some(keys) => trf!("{name}, {keys}", name = entry.name, keys = keys),
                    None => entry.name.to_string(),
                };
                let on = k == self.selected;
                let line = div()
                    .id(("command-row", k))
                    .role(Role::ListBoxOption)
                    .aria_label(label)
                    .aria_selected(on);
                context_menu::finder_row(line, glyphs::RIGHT, on, &theme)
                    .child(probe("palette-row", k))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(entry.name.clone()),
                    )
                    // Its keys at the right, as a menu's are.
                    .children(entry.keys.clone().map(|keys| {
                        div()
                            .flex_none()
                            .text_size(px(crate::ui::TEXT_SM))
                            .text_color(ink_3)
                            .child(keys)
                    }))
                    .on_mouse_move(cx.listener(move |search, _, _, cx| {
                        if search.selected != k {
                            search.selected = k;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |search, _, _, cx| search.run(ix, cx)))
            })
            .collect::<Vec<_>>();
        let typed = typing_tag(self.before_caret(cx))
            .map(|typing| typing.typed.into_owned())
            .unwrap_or_default();
        let showing_tags = !tags.names.is_empty();
        let tag_rows = tags
            .names
            .iter()
            .enumerate()
            .map(|(k, name)| {
                let line = div()
                    .id(("search-tag", k))
                    .role(Role::ListBoxOption)
                    .aria_label(name.as_str().to_owned())
                    .aria_selected(k == tags.selected);
                context_menu::finder_row(line, glyphs::TAG, k == tags.selected, &theme)
                    .child(probe("search-tag", k))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(tag_marked(name, &typed).render(highlight)),
                    )
                    .on_mouse_move(cx.listener(move |search, _, _, cx| {
                        if search.suggest != (Suggest::Open { selected: k }) {
                            search.suggest = Suggest::Open { selected: k };
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |search, _, _, cx| {
                        search.complete_tag(Some(k), cx);
                    }))
            })
            .collect::<Vec<_>>();
        let recent =
            !commands && !showing_tags && found && matches!(self.searches.shown, Shown::Recent);
        // In Commands, **Search notes** at the foot goes back to Find.
        let back = commands.then(|| {
            context_menu::dialog_item(
                "commands-back",
                tr("Search notes"),
                Some(glyphs::SEARCH),
                &theme,
            )
            .mt(px(4.))
            .child(probe("commands-back", 0))
            .on_click(cx.listener(|search, _, _, cx| search.switch(false, cx)))
        });
        let more_menu = self
            .more
            .map(|(space, at)| self.more_menu(space, at, &theme, cx));
        // Around the field as well as the list, so Up, Down and the rest
        // reach the list while the caret stays in the field.
        let keys = div()
            .key_context(CONTEXT)
            .on_action(cx.listener(|search, _: &SearchUp, _, cx| search.move_selection(-1, cx)))
            .on_action(cx.listener(|search, _: &SearchDown, _, cx| search.move_selection(1, cx)))
            .on_action(
                cx.listener(|search, _: &SearchPageUp, _, cx| search.move_selection(-PAGE, cx)),
            )
            .on_action(
                cx.listener(|search, _: &SearchPageDown, _, cx| search.move_selection(PAGE, cx)),
            )
            // `Tab` and `Shift+Tab` stay in the field, so the search never
            // stays open without the keys.
            .on_action(cx.listener(|search, _: &CompleteTag, _, cx| {
                if !search.complete_tag(None, cx) {
                    search.move_selection(1, cx);
                }
            }))
            .on_action(
                cx.listener(|search, _: &SearchBrowse, _, cx| search.open(Target::Browse, cx)),
            )
            // `Backspace` in the commands' empty field goes back to Find,
            // as deleting the `>` did: caught before the field takes it.
            .capture_action(
                cx.listener(|search, _: &crate::text_field::Backspace, _, cx| {
                    if search.commands && search.query(cx).is_empty() {
                        cx.stop_propagation();
                        search.switch(false, cx);
                    }
                }),
            );
        let body = div()
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            .child(mode_status(commands))
            .child(
                div()
                    .relative()
                    .h(px(0.))
                    .when_some(answered, |line, chars| {
                        line.child(probe("search-answer", chars))
                    }),
            )
            .when(recent, |panel| {
                panel.child(context_menu::menu_caption(tr("Recent"), &theme))
            })
            .when(commands && !listed_commands.is_empty(), |panel| {
                panel.child(context_menu::menu_caption(tr("Commands"), &theme))
            })
            .when(showing_tags, |panel| {
                panel
                    .child(context_menu::menu_caption(tr("Tags"), &theme))
                    .child(
                        div()
                            .id("search-tags")
                            .role(Role::ListBox)
                            .aria_label(tr("Tags"))
                            .flex()
                            .flex_col()
                            .gap(px(ROW_GAP))
                            .max_h(list_height)
                            .overflow_y_scroll()
                            .track_scroll(&self.tag_scroll)
                            .children(tag_rows),
                    )
            })
            .when(commands && !listed_commands.is_empty(), |panel| {
                panel.child(
                    div()
                        .id("command-rows")
                        .role(Role::ListBox)
                        .aria_label(tr("Commands"))
                        .relative()
                        .flex()
                        .flex_col()
                        .gap(px(ROW_GAP))
                        .max_h(list_height)
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .child(probe("palette", 0))
                        .children(command_rows),
                )
            })
            .when(!commands, |panel| {
                panel.child(
                    div()
                        .id("search-rows")
                        .role(Role::ListBox)
                        .aria_label(tr("Results"))
                        .flex()
                        .flex_col()
                        .gap(px(ROW_GAP))
                        .max_h(list_height)
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .children(rows),
                )
            })
            .children(empty.map(|empty| {
                div()
                    .relative()
                    .px(px(10.))
                    .py(px(10.))
                    .text_color(ink_3)
                    .child(probe("search-empty", 0))
                    .child(empty)
            }))
            .children(back)
            .children(more_menu);
        // The hints along the foot, as the design's.
        let foot =
            div()
                .flex()
                .items_center()
                .gap(px(14.))
                .map(|foot| match (commands, showing_tags) {
                    (true, _) => foot
                        .child(context_menu::finder_hint(
                            "Enter",
                            trc("finder hint", "run"),
                            &theme,
                        ))
                        .child(context_menu::finder_hint(
                            "Backspace",
                            trc("finder hint", "notes"),
                            &theme,
                        )),
                    (false, true) => foot
                        .child(context_menu::finder_hint(
                            "Tab",
                            trc("finder hint", "complete"),
                            &theme,
                        ))
                        .child(context_menu::finder_hint(
                            "Enter",
                            trc("finder hint", "open"),
                            &theme,
                        )),
                    (false, false) => foot
                        .child(context_menu::finder_hint(
                            "Enter",
                            trc("finder hint", "open"),
                            &theme,
                        ))
                        .child(context_menu::finder_hint(
                            ">",
                            trc("finder hint", "commands"),
                            &theme,
                        ))
                        .child(context_menu::finder_hint(
                            "#",
                            trc("finder hint", "tags"),
                            &theme,
                        )),
                });
        let probes: &[&'static str] = match commands {
            true => &["search-field", "palette-field"],
            false => &["search-field"],
        };
        // Find's **Browse...** at the field's end: any file Flumen opens.
        let browse = (!commands).then(|| {
            crate::ui::icon_frame(
                div()
                    .id("search-browse")
                    .role(Role::Button)
                    .aria_label(crate::key_sheet::tip(tr("Browse files"), BROWSE, cx)),
                crate::ui::H,
                crate::ui::Lit::Off,
                &theme,
            )
            .tooltip(crate::key_sheet::tooltip(tr("Browse files"), BROWSE))
            .child(crate::ui::glyph(icons::OPEN, crate::ui::ICON))
            .child(probe("search-browse", 0))
            .on_click(cx.listener(|search, _, _, cx| search.open(Target::Browse, cx)))
            .into_any_element()
        });
        context_menu::finder(
            "search-dialog",
            "search-dialog",
            probes,
            glyphs::SEARCH,
            &self.field,
            keys,
            browse,
            body,
            foot,
            &theme,
            window,
            cx,
            |_: &mut SearchOverlay, _, cx| cx.emit(SearchEvent::Dismissed),
        )
    }
}

impl SearchOverlay {
    /// A note's `...` menu in the list: the note menu's items that act on
    /// a note wherever it is, each run through `NoteMenu` as the tab's
    /// menu runs them.
    fn more_menu(
        &self,
        space: SpaceId,
        at: Point<Pixels>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let library = self.library.read(cx);
        let (starred, pdf) = library.space(space).map_or((false, false), |s| {
            (s.is_favorite(), s.layout() == Layout::Pdf)
        });
        let mut items = vec![
            NoteItem::Star,
            NoteItem::Rename,
            NoteItem::Tags,
            NoteItem::MoveToFolder,
            NoteItem::Link,
            NoteItem::Details,
            NoteItem::History,
        ];
        if !pdf {
            items.push(NoteItem::Export);
        }
        items.extend([NoteItem::Beside, NoteItem::ShowInBar, NoteItem::Trash]);
        // In groups as the note menu's: the note; details and history;
        // export; where it opens; Move to Trash.
        let starts = |item: NoteItem| {
            matches!(
                item,
                NoteItem::Details | NoteItem::Export | NoteItem::Beside | NoteItem::Trash
            )
        };
        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        for (k, item) in items.into_iter().enumerate() {
            if k > 0 && starts(item) {
                rows.push(context_menu::menu_rule(theme).into_any_element());
            }
            let label = item.label(starred);
            let danger = context_menu::is_danger(label);
            let line = div()
                .id(("search-more-item", k))
                .role(Role::MenuItem)
                .aria_label(label);
            rows.push(
                context_menu::menu_line(line, true, danger, theme)
                    .cursor_pointer()
                    .child(probe("search-more-item", k))
                    .children(
                        item.icon()
                            .map(|glyph| context_menu::menu_lead(glyph, true, danger, theme)),
                    )
                    .child(label)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(SearchEvent::Run(Box::new(NoteMenu { space, item })));
                    }))
                    .into_any_element(),
            );
        }
        anchored()
            .position(at)
            .snap_to_window_with_margin(px(8.))
            .child(
                context_menu::menu_frame(div(), theme)
                    .id("search-more-menu")
                    .role(Role::Menu)
                    .aria_label(tr("Note options"))
                    .occlude()
                    .flex()
                    .flex_col()
                    .min_w(px(220.))
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down_out(cx.listener(|search, _, _, cx| {
                        search.more = None;
                        cx.notify();
                    }))
                    .children(rows),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caret_lands_on_the_first_word_a_query_word_begins() {
        let text = "Lunch at the Caf\u{e9} M\u{fc}rren, then the theatre";
        assert_eq!(
            first_match(text, "murren"),
            Some(19),
            "diacritics fold away"
        );
        assert_eq!(first_match(text, "M\u{dc}RR"), Some(19), "and so does case");
        assert_eq!(
            first_match(text, "cafe lunch"),
            Some(0),
            "the earliest word any query word begins, whichever word it is"
        );
        assert_eq!(
            first_match(text, "the"),
            Some(9),
            "a whole word or a prefix"
        );
        assert_eq!(
            first_match(text, "eatre"),
            None,
            "a word's middle is no match"
        );
        assert_eq!(first_match(text, "zanzibar"), None);
        assert_eq!(
            first_match("e\u{301}t\u{e9} plans", "ete"),
            Some(0),
            "a decomposed accent is part of its word"
        );
        assert_eq!(
            first_match("(draft) notes", "draft!"),
            Some(1),
            "punctuation splits words"
        );
    }

    fn shows(searches: &Searches) -> Option<&str> {
        searches.shown.query()
    }

    #[test]
    fn only_the_reply_to_the_last_search_asked_is_shown() {
        let mut searches = Searches::default();
        let first = searches.ask("g").unwrap();
        let second = searches.ask("ga").unwrap();
        assert!(
            searches.answer(second, "ga".into(), Ok(vec![])),
            "the newest reply shows"
        );
        assert!(
            !searches.answer(first, "g".into(), Ok(vec![])),
            "an older reply that comes later is dropped"
        );
        assert_eq!(shows(&searches), Some("ga"));

        let third = searches.ask("gar").unwrap();
        assert_eq!(searches.ask("  "), None, "an empty field asks nothing");
        assert_eq!(shows(&searches), None, "and lists the recent Spaces");
        assert!(
            !searches.answer(third, "gar".into(), Err(SearchError::Stopped)),
            "so a reply to what it held before never shows"
        );
        assert_eq!(shows(&searches), None);

        let fourth = searches.ask("gard").unwrap();
        assert!(searches.answer(fourth, "gard".into(), Err(SearchError::Stopped)));
        assert_eq!(
            searches.shown,
            Shown::Failed {
                query: "gard".into(),
                reason: "the storage thread stopped".into()
            },
            "a failure shows as the answer, with its reason"
        );
    }

    #[test]
    fn the_list_waits_on_a_search_until_its_answer_comes() {
        let mut searches = Searches::default();
        assert!(!searches.waiting(), "a new search lists the recent Spaces");
        let first = searches.ask("t").unwrap();
        assert!(searches.waiting(), "the recent Spaces don't answer \"t\"");
        let second = searches.ask("ta").unwrap();
        assert!(!searches.answer(first, "t".into(), Ok(vec![])));
        assert!(
            searches.waiting(),
            "the answer to \"t\" doesn't answer \"ta\""
        );
        assert!(searches.answer(second, "ta".into(), Ok(vec![])));
        assert!(!searches.waiting());
        searches.ask("tax").unwrap();
        searches.ask("");
        assert!(!searches.waiting(), "an empty field is answered at once");
    }

    #[test]
    fn suggestions_list_tags_that_start_with_the_typed_text_before_those_that_hold_it() {
        let names: Vec<TagName> = ["Archive", "Deep work", "Home", "Homework", "Work", "Café"]
            .iter()
            .map(|name| TagName::parse(name).unwrap())
            .collect();
        let suggest = |typed| -> Vec<&str> {
            suggested(names.iter(), typed)
                .into_iter()
                .map(TagName::as_str)
                .collect()
        };
        assert_eq!(suggest("wo"), ["Work", "Deep work", "Homework"]);
        assert_eq!(
            suggest("HOME"),
            ["Home", "Homework"],
            "without regard to case"
        );
        assert_eq!(suggest("deep w"), ["Deep work"], "a space is part of it");
        assert_eq!(suggest("caf\u{c9}"), ["Café"]);
        assert_eq!(suggest("").len(), names.len(), "# alone lists every tag");
        assert!(suggest("zz").is_empty());
    }

    #[test]
    fn a_suggestion_marks_the_typed_part() {
        let mark = |name, typed| {
            let marked = tag_marked(&TagName::parse(name).unwrap(), typed);
            marked
                .matched
                .iter()
                .map(|range| marked.text[range.clone()].to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(mark("Homework", "WORK"), ["work"]);
        assert_eq!(mark("Café", "caf\u{c9}"), ["Café"]);
        assert!(mark("Home", "").is_empty());
    }
}
