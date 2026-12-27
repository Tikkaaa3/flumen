use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

use crate::board::{Column, Label};
use crate::calendar::{Calendar, CalendarEntry, GoogleAccount, TaskEvent};
use crate::companion::{Companion, IconPlace, MonitorKey};
use crate::connection::Connection;
use crate::document::{
    Block, BlockKind, Copied, Document, RecordId, Records, Selected, Selection, Tx,
};
use crate::edit::{Class, Edit, apply, apply_shortcut, shortcut};
use crate::folder::Folder;
use crate::fsrs::CardSchedule;
use crate::history::{History, Step};
use crate::id::{
    BlockId, BoxId, CompletionId, LinkId, SessionId, ShapeId, SpaceId, StrokeId, TagId,
};
use crate::id::{CalendarId, ColumnId, ConnectionId, FolderId, LabelId, TaskId};
use crate::ink::Stroke;
use crate::link::Link;
use crate::marks::Marks;
use crate::pdf::{PdfFile, PdfMarks};
use crate::playlist::Playlist;
use crate::prefs::Prefs;
use crate::repeat::Completion;
use crate::session::FocusSession;
use crate::shape::Shape;
use crate::space::{Layout, Lifecycle, Space, Title};
use crate::tag::Tag;
use crate::task::Task;
use crate::textbox::TextBox;
use crate::time::Timestamp;
use crate::timer::Timer;
use crate::ui::{Page, UiState};
use crate::viewport::Viewport;

/// One durable fact, always a full record. Applying the last change per
/// record reaches the same rows as applying all of them.
#[derive(Clone, PartialEq, Debug)]
pub enum Change {
    Space(Space),
    Ui(UiState),
    Block(Block),
    /// Keyed like `Block` with the same id, so a remove and a restore in one
    /// autosave window coalesce to the restore. `space` lets the store check
    /// that no row of a Space it is loading is still pending.
    BlockRemoved {
        space: SpaceId,
        id: BlockId,
    },
    Stroke(Stroke),
    /// Keyed like `Stroke`, as `BlockRemoved` is keyed like `Block`.
    StrokeRemoved {
        space: SpaceId,
        id: StrokeId,
    },
    TextBox(TextBox),
    /// Keyed like `TextBox`, as `BlockRemoved` is keyed like `Block`.
    TextBoxRemoved {
        space: SpaceId,
        id: BoxId,
    },
    Connection(Connection),
    /// Keyed like `Connection`, as `BlockRemoved` is keyed like `Block`.
    ConnectionRemoved {
        space: SpaceId,
        id: ConnectionId,
    },
    Shape(Shape),
    /// Keyed like `Shape`, as `BlockRemoved` is keyed like `Block`.
    ShapeRemoved {
        space: SpaceId,
        id: ShapeId,
    },
    /// Where a canvas was last viewed, one per Space.
    View {
        space: SpaceId,
        view: Viewport,
    },
    Task(Task),
    /// One column of the board, keyed by its id. A deleted one stays as a
    /// row, so a trashed card can name it.
    Column(Column),
    /// One of the board's labels, keyed by its id. A deleted one stays as a
    /// row, so a card that still names it loads.
    Label(Label),
    Session(FocusSession),
    /// Keyed like `Session`. A removed session's links are removed in the
    /// same batch.
    SessionRemoved {
        id: SessionId,
    },
    Link(Link),
    /// Keyed like `Link`.
    LinkRemoved {
        id: LinkId,
    },
    /// The whole timer, picks included. One per database.
    Timer(Timer),
    Prefs(Prefs),
    /// The link to what someone listens to in a session. One per database.
    Playlist(Playlist),
    /// The capture box's unsent text. One per database, apart from `Ui`,
    /// which every navigation rewrites.
    CaptureDraft(String),
    /// The floating companion's settings. One per database.
    Companion(Companion),
    /// Where the icon sits on one monitor. Keyed by its monitor.
    IconPlace(IconPlace),
    /// A tag's name. Which Spaces carry it is in each `Space`.
    Tag(Tag),
    /// A folder of the notes bar's tree, deleted ones too. Which notes it
    /// holds is in each `Space`.
    Folder(Folder),
    /// Keyed like `Tag`. Every Space that carried it is in the same batch
    /// without it.
    TagRemoved {
        id: TagId,
    },
    /// Keyed like `Space`: an empty scratch note removed for good. Each of
    /// its block rows is removed in the same batch.
    SpaceRemoved {
        id: SpaceId,
    },
    /// One check of a repeating task.
    Completion(Completion),
    /// Keyed like `Completion`: a check taken back.
    CompletionRemoved {
        id: CompletionId,
    },
    /// A calendar Flumen reads. Removing one removes each of its entries in
    /// the same batch.
    Calendar(Calendar),
    /// Keyed like `Calendar`.
    CalendarRemoved {
        id: CalendarId,
    },
    /// What a calendar sent, keyed by its calendar and key.
    CalendarEntry(CalendarEntry),
    /// Keyed like `CalendarEntry`.
    CalendarEntryRemoved {
        calendar: CalendarId,
        key: String,
    },
    /// A task's link to its Google event, keyed by its task.
    TaskEvent(TaskEvent),
    /// Keyed like `TaskEvent`.
    TaskEventRemoved {
        task: TaskId,
    },
    /// The signed-in Google account, or none. One per database.
    Google(Option<GoogleAccount>),
    /// A PDF note's file record. Keyed by its Space.
    Pdf(PdfFile),
    /// A PDF's text, one entry per page, for search. Keyed by its Space.
    PdfText {
        space: SpaceId,
        pages: Vec<String>,
    },
    /// A PDF note's markups and whether its file is behind. Keyed by its
    /// Space.
    PdfMarks(PdfMarks),
    /// FSRS scheduling state for one cloze of a flashcard block, cloze 0
    /// for a plain card. Keyed by its block and cloze.
    CardSchedule(CardSchedule),
    /// Keyed like `CardSchedule`.
    CardScheduleRemoved {
        space: SpaceId,
        block: BlockId,
        cloze: u16,
    },
    /// Whether a flashcard block is left out of study. Keyed by its block.
    CardSuspended {
        space: SpaceId,
        block: BlockId,
        on: bool,
    },
}

/// Where changes go. flumen-store's `Writer` implements it. Tests use a `Vec`.
pub trait Persist {
    /// Called once per verb with every record the verb changed, never with
    /// an empty batch. The store commits a batch whole or not at all.
    fn persist(&mut self, changes: Vec<Change>);

    /// Asks for what was persisted so far to be committed without waiting
    /// out an autosave window. The caller doesn't wait for the commit. A
    /// sink with no window has nothing to do.
    fn commit_now(&mut self) {}

    /// Asks for a version of `space` as it is now to be kept in its
    /// history, before a change that undo may not reach, such as a restore,
    /// an import, or an AI app's edit. A sink with no history has nothing to
    /// do.
    fn keep_version(&mut self, _space: SpaceId) {}

    /// `keep_version`, naming the AI app whose change the note now holds,
    /// after it made it. A sink with no history keeps it as `keep_version`.
    fn keep_version_by(&mut self, space: SpaceId, author: Option<AiAuthor>) {
        let _ = author;
        self.keep_version(space);
    }
}

impl Persist for Vec<Vec<Change>> {
    fn persist(&mut self, changes: Vec<Change>) {
        self.push(changes);
    }
}

/// The `limit` greatest of `items` by `key`, greatest first. It compares
/// each item with the least one kept, and only the few that pass with the
/// rest, so its cost grows with the items and not with sorting them.
fn greatest<T, K: Ord>(
    items: impl Iterator<Item = T>,
    limit: usize,
    key: impl Fn(&T) -> K,
) -> Vec<T> {
    let mut kept: Vec<T> = Vec::with_capacity(limit);
    if limit == 0 {
        return kept;
    }
    for item in items {
        let k = key(&item);
        if kept.len() == limit {
            if kept.last().is_some_and(|least| key(least) >= k) {
                continue;
            }
            kept.pop();
        }
        let at = kept.partition_point(|other| key(other) > k);
        kept.insert(at, item);
    }
    kept
}

/// What the store loads at startup. Tasks, sessions, links, the timer, and
/// the prefs are small, so all of them load.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct Snapshot {
    pub spaces: Vec<Space>,
    pub ui: UiState,
    /// The open Space's document when it is active, loaded while GPUI
    /// starts so the first frame shows the text.
    pub open_document: Option<Document>,
    /// The Inbox's document, so a capture never waits for a load. `None`
    /// when the Inbox is the open Space, whose document is the one above,
    /// and when its rows don't parse.
    pub inbox_document: Option<Document>,
    pub tasks: Vec<Task>,
    /// Every column of the board, deleted ones too.
    pub columns: Vec<Column>,
    /// Every label of the board, deleted ones too.
    pub labels: Vec<Label>,
    /// Every folder of the notes bar, deleted ones too.
    pub folders: Vec<Folder>,
    pub sessions: Vec<FocusSession>,
    pub links: Vec<Link>,
    /// As stored. `Library::open` repairs it and catches it up.
    pub timer: Timer,
    pub prefs: Prefs,
    pub playlist: Playlist,
    /// The capture box's unsent text.
    pub capture_draft: String,
    pub companion: Companion,
    /// In monitor order.
    pub icon_places: Vec<IconPlace>,
    /// Every tag a Space names, with no two sharing a key.
    pub tags: Vec<Tag>,
    /// Every check of a repeating task, oldest first.
    pub completions: Vec<Completion>,
    pub calendars: Vec<Calendar>,
    pub calendar_entries: Vec<CalendarEntry>,
    pub task_events: Vec<TaskEvent>,
    pub google: Option<GoogleAccount>,
    /// Every PDF note's file record.
    pub pdfs: Vec<PdfFile>,
    /// Every PDF note's markups and save state that has any.
    pub pdf_marks: Vec<PdfMarks>,
    /// Stored FSRS schedules for reviewed flashcard blocks and clozes.
    pub card_schedules: Vec<CardSchedule>,
    /// Every suspended flashcard block, with its Space.
    pub card_suspended: Vec<(SpaceId, BlockId)>,
    /// Every line that links to a note, from the store's index.
    pub note_links: Vec<StoredNoteLink>,
}

/// The single owner of the state the UI renders.
///
/// Each verb changes memory and hands every changed record to the sink as
/// one batch before it returns, so state can't change without being saved.
/// A verb that changes nothing persists nothing.
///
/// Invariants: `ui.open_space` names an active Space or is `None`. Every tag
/// a Space carries is held, and every held tag is on a Space, active or
/// trashed.
pub struct Library<P: Persist> {
    spaces: BTreeMap<SpaceId, Space>,
    tags: Tags,
    ui: UiState,
    /// Loaded at most once per session and never evicted, so a document's
    /// rows are never pending in the store while it loads.
    documents: trial::Docs,
    /// The earlier version each note shows in its place, read-only, while
    /// its history is open on one.
    previews: HashMap<SpaceId, Document>,
    /// How many previews were made, so each one's revisions are its own.
    preview_revs: u64,
    tasks: Tasks,
    /// The board's columns, deleted ones too.
    columns: BTreeMap<ColumnId, Column>,
    /// The board's labels, deleted ones too.
    labels: BTreeMap<LabelId, Label>,
    /// The notes bar's folders, deleted ones too.
    folders: BTreeMap<FolderId, Folder>,
    completions: Completions,
    links: Links,
    sessions: BTreeMap<SessionId, FocusSession>,
    timer: Timer,
    prefs: Prefs,
    playlist: Playlist,
    /// The time set by hand for the next countdown, until it starts or what
    /// it works on changes. It is not saved.
    countdown_set: Option<i64>,
    /// What a session that restricts its notes last refused to open.
    blocked: Option<Blocked>,
    /// The notes made by a New action, each with the folder it was made
    /// in, while they may still be removed untouched. Not saved here: the
    /// tabs file keeps it.
    made_new: HashMap<SpaceId, Option<FolderId>>,
    /// Beside `ui`, not in it: `UiState` is `Copy` and is rewritten on
    /// every navigation.
    capture_draft: String,
    companion: Companion,
    icon_places: BTreeMap<MonitorKey, IconPlace>,
    calendars: calendars::Calendars,
    /// Each PDF note's file, by its Space.
    pdfs: BTreeMap<SpaceId, PdfFile>,
    /// Each PDF note's markups and save state, by its Space. A note with no
    /// entry has none and is not behind.
    pdf_marks: BTreeMap<SpaceId, PdfMarks>,
    /// Each card's schedules and suspension.
    card_study: study::CardStudy,
    /// What links to each note, and the titles note links last showed.
    note_links: note_links::NoteLinks,
    /// The tag that lets AI apps see a note, from Settings, AI apps; the
    /// app sets it with `set_ai_tag`. Folders shared with AI apps put it on
    /// their notes.
    ai_tag: crate::tag::TagName,
    /// What the last folder or sharing verb did to the AI tag, for Undo.
    ai_tagging: ai_tagging::AiTagging,
    /// The notes Connect copies into AI apps, which the app names
    /// (`set_plain_notes`): what the user types into one lands as plain
    /// text. Not saved.
    plain_notes: std::collections::BTreeSet<SpaceId>,
    sink: trial::Sink<P>,
    /// The state from before the open trial, if one is open.
    before: Option<Box<trial::Before>>,
}

/// What a verb that changes a tracked line returns when the line's
/// document isn't in memory. The caller loads the document, attaches it,
/// and calls the verb again.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct NeedsDocument(pub SpaceId);

/// A document with its undo history, which is shared by every view of it.
#[derive(Clone)]
struct Loaded {
    document: Document,
    history: History,
}

impl Loaded {
    fn new(document: Document) -> Loaded {
        Loaded {
            document,
            history: History::default(),
        }
    }
}

impl<P: Persist> Library<P> {
    /// Clears an `open_space` that names a missing or trashed Space, checks
    /// the tracked lines of the open document and of the Inbox's, repairs
    /// the timer and its sessions, and catches the timer up to `now`,
    /// persisting each repair.
    pub fn open(snapshot: Snapshot, sink: P, now: Timestamp) -> Self {
        let mut library = Library {
            spaces: snapshot
                .spaces
                .into_iter()
                .map(|space| (space.id(), space))
                .collect(),
            tags: Tags::new(snapshot.tags),
            ui: snapshot.ui,
            documents: trial::Docs::default(),
            previews: HashMap::new(),
            preview_revs: 0,
            tasks: Tasks::new(snapshot.tasks),
            columns: snapshot
                .columns
                .into_iter()
                .map(|column| (column.id(), column))
                .collect(),
            labels: snapshot
                .labels
                .into_iter()
                .map(|label| (label.id(), label))
                .collect(),
            folders: snapshot
                .folders
                .into_iter()
                .map(|folder| (folder.id(), folder))
                .collect(),
            completions: Completions::new(snapshot.completions),
            links: Links::new(snapshot.links),
            sessions: snapshot
                .sessions
                .into_iter()
                .map(|session| (session.id(), session))
                .collect(),
            timer: snapshot.timer,
            prefs: snapshot.prefs,
            playlist: snapshot.playlist,
            countdown_set: None,
            blocked: None,
            made_new: HashMap::new(),
            capture_draft: snapshot.capture_draft,
            companion: snapshot.companion,
            icon_places: snapshot
                .icon_places
                .into_iter()
                .map(|place| (place.monitor().clone(), place))
                .collect(),
            calendars: calendars::Calendars::new(
                snapshot.calendars,
                snapshot.calendar_entries,
                snapshot.task_events,
                snapshot.google,
            ),
            pdfs: snapshot
                .pdfs
                .into_iter()
                .map(|pdf| (pdf.space(), pdf))
                .collect(),
            pdf_marks: snapshot
                .pdf_marks
                .into_iter()
                .map(|marks| (marks.space(), marks))
                .collect(),
            card_study: study::CardStudy::new(snapshot.card_schedules, snapshot.card_suspended),
            note_links: note_links::NoteLinks::default(),
            ai_tag: parse_allowlist_tag(DEFAULT_AI_TAG).expect("the default AI tag is a tag name"),
            ai_tagging: ai_tagging::AiTagging::default(),
            plain_notes: std::collections::BTreeSet::new(),
            sink: trial::Sink::new(sink),
            before: None,
        };
        library.note_links =
            note_links::NoteLinks::new(snapshot.note_links, library.spaces.values());
        for document in [snapshot.open_document, snapshot.inbox_document]
            .into_iter()
            .flatten()
        {
            library.attach_document(document, now);
        }
        if let Some(id) = library.ui.open_space()
            && !library.is_active(id)
        {
            let mut batch = vec![];
            library.set_ui(library.ui.showing(library.ui.page(), None), &mut batch);
            library.commit(batch);
        }
        library.drop_unused_tags();
        library.resume_timer_at_load(now);
        // A session that restricts its notes comes back with only them open.
        if let Some(id) = library.ui.open_space()
            && !library.may_open(id)
        {
            let mut batch = vec![];
            library.set_ui(library.ui.showing(library.ui.page(), None), &mut batch);
            library.commit(batch);
        }
        library
    }

    /// Creates an untitled Space and opens it on the Spaces page.
    pub fn create_space(&mut self, layout: Layout, now: Timestamp) -> SpaceId {
        let space = Space::new(layout, now);
        let id = space.id();
        self.spaces.insert(id, space.clone());
        self.documents
            .insert(id, Loaded::new(Document::new(id, layout)));
        let mut batch = vec![Change::Space(space)];
        self.set_ui(self.ui.showing(Page::Spaces, Some(id)), &mut batch);
        self.commit(batch);
        id
    }

    /// The user names a note: as [`Library::rename_space`], and in a note
    /// Connect copies into AI apps (`set_plain_notes`) the name lands as
    /// plain text, as typing there does.
    pub fn rename_space_typed(&mut self, id: SpaceId, text: &str, now: Timestamp) {
        match self.plain_notes.contains(&id) {
            true => self.rename_space(id, &crate::plain::plain_only(text), now),
            false => self.rename_space(id, text, now),
        }
    }

    /// Naming a note fixes its name, so it no longer follows the first
    /// line, and takes the scratch tag off. Blank text hands the name back
    /// to the first line. A trashed Space can't be renamed, and neither can
    /// the Inbox.
    pub fn rename_space(&mut self, id: SpaceId, text: &str, now: Timestamp) {
        let title = Title::parse(text);
        let fixed = title.is_some();
        let mut batch = vec![];
        self.change(id, &mut batch, |space| {
            if space.is_inbox() || !space.is_active() {
                return false;
            }
            let follows = space.set_auto_title(!fixed);
            if space.title() == title.as_ref() {
                return follows;
            }
            space.set_title(title, now);
            true
        });
        if batch.is_empty() {
            return;
        }
        if fixed {
            self.unscratch(id, &mut batch);
        } else {
            self.retitle_loaded(id, &mut batch);
        }
        self.commit(batch);
    }

    /// Moves the Space to the Trash and closes it if it was open. The Inbox
    /// can't be trashed.
    pub fn trash_space(&mut self, id: SpaceId, now: Timestamp) {
        if id == SpaceId::INBOX {
            return;
        }
        let mut batch = vec![];
        self.change(id, &mut batch, |space| {
            if !space.is_active() {
                return false;
            }
            space.trash(now);
            true
        });
        if self.ui.open_space() == Some(id) {
            self.set_ui(self.ui.showing(self.ui.page(), None), &mut batch);
        }
        self.commit(batch);
    }

    /// Returns a trashed Space to the list. It does not reopen it. A note
    /// whose folder went to the Trash with it brings that folder, and the
    /// ones above it trashed with it, back too, so it lands where it was.
    /// When that puts it outside every shared folder, a tag sharing gave it
    /// comes off, as a move out does; brought back inside one, it takes it.
    pub fn restore_space(&mut self, id: SpaceId, now: Timestamp) {
        let trashed = match self.spaces.get(&id).map(Space::lifecycle) {
            Some(Lifecycle::Trashed { at }) => at,
            _ => return,
        };
        let shared = self.shared_before([id]);
        let mut batch = vec![];
        self.change(id, &mut batch, |space| {
            space.restore(now);
            true
        });
        self.commit(batch);
        let folder = self.spaces.get(&id).and_then(Space::folder);
        self.revive_folder_chain(folder, trashed, now);
        let mut batch = vec![];
        self.follow_shared(shared, now, &mut batch);
        self.commit(batch);
    }

    /// Opens an active Space, which also navigates to the Spaces page, and
    /// notes when, for `recent`. Every way of opening a note comes through
    /// here or `ask_to_open`, so a session that restricts its notes refuses
    /// the others in one place.
    pub fn open_space(&mut self, id: SpaceId, now: Timestamp) {
        if self.is_active(id) && self.ask_to_open(id) {
            let mut batch = vec![];
            self.change(id, &mut batch, |space| {
                let before = space.opened_at();
                space.open(now);
                space.opened_at() != before
            });
            self.set_ui(self.ui.showing(Page::Spaces, Some(id)), &mut batch);
            self.commit(batch);
        }
    }

    /// Shows `page`. The open Space stays, so going back to the tabs shows
    /// it again.
    pub fn navigate(&mut self, page: Page) {
        let mut batch = vec![];
        self.set_ui(self.ui.showing(page, self.ui.open_space()), &mut batch);
        self.commit(batch);
    }

    /// Shows the tabs with no note open, as the new tab page does.
    pub fn close_space(&mut self) {
        let mut batch = vec![];
        self.set_ui(self.ui.showing(Page::Spaces, None), &mut batch);
        self.commit(batch);
    }

    pub fn space(&self, id: SpaceId) -> Option<&Space> {
        self.spaces.get(&id)
    }

    /// Active Spaces, newest first, without the Inbox, which every list
    /// draws on its own or leaves out.
    pub fn active(&self) -> impl Iterator<Item = &Space> {
        let mut spaces: Vec<&Space> = self
            .spaces
            .values()
            .filter(|s| s.is_active() && !s.is_inbox())
            .collect();
        spaces.sort_by_key(|s| Reverse((s.created_at(), s.id())));
        spaces.into_iter()
    }

    /// Up to `limit` active Spaces, the one used last first, without the
    /// Inbox.
    pub fn recent(&self, limit: usize) -> Vec<&Space> {
        self.recent_where(limit, |_| true)
    }

    /// Up to `limit` of the active Spaces `keep` allows, the one used last
    /// first, without the Inbox. A page calls this on every frame, so it
    /// never sorts the Spaces it leaves out.
    pub fn recent_where(&self, limit: usize, keep: impl Fn(&Space) -> bool) -> Vec<&Space> {
        let spaces = self
            .spaces
            .values()
            .filter(|s| s.is_active() && !s.is_inbox() && keep(s));
        greatest(spaces, limit, |s| (s.last_used(), s.id()))
    }

    /// Trashed Spaces, most recently trashed first.
    pub fn trashed(&self) -> impl Iterator<Item = &Space> {
        let mut spaces: Vec<(Timestamp, &Space)> = self
            .spaces
            .values()
            .filter_map(|s| match s.lifecycle() {
                Lifecycle::Trashed { at } => Some((at, s)),
                Lifecycle::Active => None,
            })
            .collect();
        spaces.sort_by_key(|(at, s)| Reverse((*at, s.id())));
        spaces.into_iter().map(|(_, s)| s)
    }

    pub fn ui(&self) -> &UiState {
        &self.ui
    }

    pub fn document(&self, space: SpaceId) -> Option<&Document> {
        self.documents.get(&space).map(|loaded| &loaded.document)
    }

    /// True for an active Space whose document isn't in memory yet. A PDF
    /// note's document holds what is drawn on its pages.
    pub fn needs_document(&self, space: SpaceId) -> bool {
        self.is_active(space) && !self.documents.contains_key(&space)
    }

    /// Adds a document the store loaded. Ignored when the document is
    /// already in memory, because memory is newer, or when it was built for
    /// another layout than its Space's. Batches commit whole, so the
    /// document's tracked lines already agree with their tasks unless the
    /// file was edited by hand, and any difference is repaired in one batch.
    pub fn attach_document(&mut self, document: Document, now: Timestamp) {
        let space = document.space();
        if self.documents.contains_key(&space)
            || self
                .spaces
                .get(&space)
                .is_none_or(|s| s.layout() != document.layout())
        {
            return;
        }
        let mut batch = vec![];
        self.tasks.check(&document, now, &mut batch);
        notes::retitle(&mut self.spaces, &document, &mut batch);
        self.documents.insert(space, Loaded::new(document));
        self.commit(batch);
        self.relabel_loaded(space, now);
    }

    /// Applies one edit to an active Space's document at what the view has
    /// selected. Returns what is selected after it, or `None` when the Space
    /// can't be edited, the edit names a missing block or stroke, its points
    /// are empty or not finite, or it edits text without a text selection.
    /// A stroke edit keeps the selection, so undoing it doesn't move the
    /// caret. An edit that leaves every block and
    /// stroke as it was persists nothing and records no step, but still
    /// returns where the selection lands, so pasting "a" over a selected "a"
    /// collapses the selection. A Markdown shortcut is a second batch and a
    /// second undo step.
    pub fn edit(
        &mut self,
        space: SpaceId,
        at: Selected,
        edit: Edit,
        now: Timestamp,
    ) -> Option<Selected> {
        // A view showing an earlier version edits nothing.
        if self.previewing(space) {
            return None;
        }
        // What the user types or pastes into a note Connect copies into AI
        // apps lands as plain text. Undo and redo are other verbs, so they
        // bring back what was there.
        let edit = match self.plain_notes.contains(&space) {
            true => edit.into_plain(),
            false => edit,
        };
        self.edit_shown_or_not(space, at, edit, now)
    }

    /// `edit`, also while the note shows an earlier version: a joined
    /// task's line follows the task even then.
    fn edit_shown_or_not(
        &mut self,
        space: SpaceId,
        at: Selected,
        edit: Edit,
        now: Timestamp,
    ) -> Option<Selected> {
        let selected = self.edit_document(space, at, edit, now);
        self.follow_titles(vec![space], now);
        selected
    }

    fn edit_document(
        &mut self,
        space: SpaceId,
        at: Selected,
        edit: Edit,
        now: Timestamp,
    ) -> Option<Selected> {
        if !self.is_active(space) {
            return None;
        }
        let Library {
            spaces,
            documents,
            tasks,
            sink,
            pdfs,
            pdf_marks,
            card_study,
            ..
        } = self;
        let Loaded { document, history } = documents.get_mut(&space)?;
        let at = document.clamp_selected(at)?;
        let edit = titled_cards(edit, spaces)?.validated(document)?;

        let mut tx = Tx::new(document, now);
        let applied = apply(&mut tx, &at, &edit)?;
        let records = tx.finish();
        let selected = document
            .clamp_selected(applied.selected)
            .unwrap_or(Selected::Nothing);
        if records.is_empty() {
            return Some(selected);
        }
        let mut batch = changes(document, &records, tasks, now);
        prune_card_study(document, &records, card_study, &mut batch);
        notes::touched(spaces, document, now, &mut batch);
        pdfs::mark_behind(pdfs, pdf_marks, &mut batch);
        sink.persist(batch);
        history.record(document, records, at, selected.clone(), applied.class, now);

        if let Some(head) = selected.text().map(|s| s.head)
            && let Some(fired) = shortcut(document, &edit, head)
        {
            let mut tx = Tx::new(document, now);
            let shortcut = apply_shortcut(&mut tx, head, fired);
            let records = tx.finish();
            let mut batch = changes(document, &records, tasks, now);
            prune_card_study(document, &records, card_study, &mut batch);
            notes::touched(spaces, document, now, &mut batch);
            pdfs::mark_behind(pdfs, pdf_marks, &mut batch);
            sink.persist(batch);
            history.record(
                document,
                records,
                selected,
                shortcut.selected.clone(),
                shortcut.class,
                now,
            );
            return Some(shortcut.selected);
        }
        Some(selected)
    }

    /// Keeps where an active canvas is viewed. Persists it when it changed,
    /// with no undo step and without moving the Space's `updated_at`,
    /// since viewing isn't editing.
    pub fn set_view(&mut self, space: SpaceId, view: Viewport) {
        if !self.is_active(space) {
            return;
        }
        if let Some(loaded) = self.documents.get_mut(&space)
            && loaded.document.set_view(view)
        {
            self.sink.persist(vec![Change::View { space, view }]);
        }
    }

    /// From now until `release_step`, every edit of `space` joins one undo
    /// step: Vim's change and the text typed after it. Holds nest; each
    /// `hold_step` needs its own `release_step`.
    pub fn hold_step(&mut self, space: SpaceId) {
        if let Some(loaded) = self.documents.get_mut(&space) {
            loaded.history.hold();
        }
    }

    /// Ends the innermost `hold_step`.
    pub fn release_step(&mut self, space: SpaceId) {
        if let Some(loaded) = self.documents.get_mut(&space) {
            loaded.history.release(&loaded.document);
        }
    }

    /// Whether a `hold_step` on `space` is still open.
    pub fn holds_step(&self, space: SpaceId) -> bool {
        self.documents
            .get(&space)
            .is_some_and(|loaded| loaded.history.is_held())
    }

    /// Whether note `space` has an undone step to redo.
    pub fn has_redo(&self, space: SpaceId) -> bool {
        self.documents
            .get(&space)
            .is_some_and(|loaded| loaded.history.has_redo())
    }

    /// Restores the records of the last step and returns what was selected
    /// before it. Persists like an edit. Ends every hold first.
    pub fn undo(&mut self, space: SpaceId, now: Timestamp) -> Option<Selected> {
        let selected = self.step(space, now, History::take_undo, History::push_redo);
        self.follow_titles(vec![space], now);
        selected
    }

    /// Undoes the last step made since the outer `hold_step`, which stays
    /// open, as `u` inside a Vim macro does. `None` when the hold made no
    /// step yet, or none is open.
    pub fn undo_held(&mut self, space: SpaceId, now: Timestamp) -> Option<Selected> {
        let selected = self.step(space, now, History::take_held_undo, History::push_redo);
        self.follow_titles(vec![space], now);
        selected
    }

    /// Redoes inside an open `hold_step`, which stays open: `Ctrl+R`
    /// inside a Vim macro.
    pub fn redo_held(&mut self, space: SpaceId, now: Timestamp) -> Option<Selected> {
        let selected = self.step(space, now, History::take_held_redo, History::push_undo);
        self.follow_titles(vec![space], now);
        selected
    }

    /// Restores the records of the last undone step and returns what was
    /// selected after it.
    pub fn redo(&mut self, space: SpaceId, now: Timestamp) -> Option<Selected> {
        let selected = self.step(space, now, History::take_redo, History::push_undo);
        self.follow_titles(vec![space], now);
        selected
    }

    fn step(
        &mut self,
        space: SpaceId,
        now: Timestamp,
        take: fn(&mut History) -> Option<Step>,
        push_reverse: fn(&mut History, Step),
    ) -> Option<Selected> {
        if !self.is_editable(space) {
            return None;
        }
        let Library {
            spaces,
            documents,
            tasks,
            sink,
            pdfs,
            pdf_marks,
            card_study,
            ..
        } = self;
        let Loaded { document, history } = documents.get_mut(&space)?;
        let step = take(history)?;
        let mut tx = Tx::new(document, now);
        for record in step.records {
            tx.restore(record);
        }
        let records = tx.finish();
        let mut batch = vec![];
        if !records.is_empty() {
            batch = changes(document, &records, tasks, now);
            prune_card_study(document, &records, card_study, &mut batch);
            notes::touched(spaces, document, now, &mut batch);
            pdfs::mark_behind(pdfs, pdf_marks, &mut batch);
        }
        let mut marks = vec![];
        if let Some(held) = pdf_marks.get_mut(&space) {
            marks = pdfs::put_all(held, step.marks);
            if !marks.is_empty() {
                batch.push(Change::PdfMarks(held.clone()));
            }
        }
        if !batch.is_empty() {
            sink.persist(batch);
        }
        let restored = step.restore.clone();
        push_reverse(
            history,
            Step {
                records,
                marks,
                restore: step.other,
                other: step.restore,
            },
        );
        Some(restored)
    }

    /// Appends imported flashcards (preserving inline marks) to an active
    /// non-PDF note. Returns the number of cards added.
    pub fn import_cards(
        &mut self,
        space: SpaceId,
        cards: Vec<(String, Marks)>,
        now: Timestamp,
    ) -> Result<usize, QuickRefused> {
        let copies: Vec<Copied> = cards
            .into_iter()
            .filter(|(text, _)| !text.trim().is_empty())
            .map(|(text, marks)| Copied::with_marks(BlockKind::Card, text, marks, now))
            .collect();
        let count = copies.len();
        if count == 0 {
            return Ok(0);
        }
        let Some(meta) = self.spaces.get(&space) else {
            return Err(QuickRefused::NoNote);
        };
        if !meta.is_active() || meta.is_inbox() || meta.layout() == Layout::Pdf {
            return Err(QuickRefused::NoNote);
        }
        let Library {
            spaces,
            documents,
            tasks,
            sink,
            ..
        } = self;
        let Some(loaded) = documents.get_mut(&space) else {
            return Err(QuickRefused::NeedsDocument(space));
        };
        // An import is never final: the note's history keeps it as it was.
        sink.keep_version(space);
        let origin = match loaded.document.layout() {
            Layout::Pages => None,
            Layout::Pdf => return Err(QuickRefused::NoNote),
            Layout::Canvas => Some(
                Some(loaded.document.beside_everything())
                    .filter(|origin| origin.iter().all(|v| v.is_finite()))
                    .ok_or(QuickRefused::NoNote)?,
            ),
        };
        let mut tx = Tx::new(&mut loaded.document, now);
        match origin {
            None => {
                tx.append_filling(copies);
            }
            Some(origin) => tx.add_box_of(origin, copies),
        }
        let records = tx.finish();
        let mut batch = changes(&loaded.document, &records, tasks, now);
        touch(spaces, space, now, &mut batch);
        notes::retitle(spaces, &loaded.document, &mut batch);
        sink.persist(batch);
        loaded.history.record(
            &loaded.document,
            records,
            Selected::Nothing,
            Selected::Nothing,
            Class::Standalone,
            now,
        );
        self.sink.commit_now();
        Ok(count)
    }

    /// Creates a new Note Page populated with imported flashcards and opens it.
    pub fn import_cards_as_new_note(
        &mut self,
        title: Option<&str>,
        cards: Vec<(String, Marks)>,
        now: Timestamp,
    ) -> Option<(SpaceId, usize)> {
        let copies: Vec<Copied> = cards
            .into_iter()
            .filter(|(text, _)| !text.trim().is_empty())
            .map(|(text, marks)| Copied::with_marks(BlockKind::Card, text, marks, now))
            .collect();
        let count = copies.len();
        if count == 0 {
            return None;
        }
        let mut space = Space::new(Layout::Pages, now);
        if let Some(title) = title.and_then(Title::parse) {
            space.set_title(Some(title), now);
            space.set_auto_title(false);
        }
        let id = space.id();
        self.spaces.insert(id, space.clone());
        let mut batch = vec![Change::Space(space)];
        let Library {
            spaces,
            documents,
            tasks,
            ..
        } = self;
        let loaded = documents
            .entry(id)
            .or_insert_with(|| Loaded::new(Document::new(id, Layout::Pages)));
        let mut tx = Tx::new(&mut loaded.document, now);
        tx.append_filling(copies);
        let records = tx.finish();
        batch.extend(changes(&loaded.document, &records, tasks, now));
        notes::retitle(spaces, &loaded.document, &mut batch);
        let end = loaded
            .document
            .end()
            .map_or(Selected::Nothing, |at| Selected::Text(Selection::caret(at)));
        loaded.history.record(
            &loaded.document,
            records,
            Selected::Nothing,
            end,
            Class::Standalone,
            now,
        );
        self.set_ui(self.ui.showing(Page::Spaces, Some(id)), &mut batch);
        self.commit(batch);
        let _ = self.join_session(id, now);
        self.sink.commit_now();
        Some((id, count))
    }

    fn is_active(&self, id: SpaceId) -> bool {
        self.spaces.get(&id).is_some_and(Space::is_active)
    }

    /// Adds the Space to the batch when `edit` reports that it changed it.
    fn change(
        &mut self,
        id: SpaceId,
        batch: &mut Vec<Change>,
        edit: impl FnOnce(&mut Space) -> bool,
    ) {
        if let Some(space) = self.spaces.get_mut(&id)
            && edit(space)
        {
            batch.push(Change::Space(space.clone()));
        }
    }

    fn set_ui(&mut self, ui: UiState, batch: &mut Vec<Change>) {
        if self.ui != ui {
            self.ui = ui;
            batch.push(Change::Ui(ui));
        }
    }

    fn commit(&mut self, mut batch: Vec<Change>) {
        self.mark_pdfs_behind(&mut batch);
        if batch.is_empty() {
            return;
        }
        let mut retitled = vec![];
        for change in &batch {
            match change {
                Change::Space(space) => retitled.push(space.id()),
                Change::SpaceRemoved { id } => self.forget_note_links(*id),
                _ => {}
            }
        }
        // The changes carry no clock; a relabel's step and rows only need
        // one that is no earlier than the last edit.
        let now = batch
            .iter()
            .filter_map(|change| match change {
                Change::Space(space) => Some(space.updated_at()),
                _ => None,
            })
            .max();
        self.sink.persist(batch);
        if let Some(now) = now {
            self.follow_titles(retitled, now);
        }
    }
}

/// Keeps the study state of any block that was removed or is no longer a
/// card block, emitting its removal in the same batch, and brings it back
/// for a block that undo or redo makes a card again.
fn prune_card_study(
    document: &Document,
    records: &Records,
    study: &mut study::CardStudy,
    batch: &mut Vec<Change>,
) {
    study.follow(document, records, batch);
}

/// The current state of every block, stroke, and box in `records`, as
/// changes. The one place document records become a batch, so it also
/// keeps each tracked line's task mirroring its block, in the same batch.
fn changes(
    document: &Document,
    records: &Records,
    tasks: &mut Tasks,
    now: Timestamp,
) -> Vec<Change> {
    let space = document.space();
    let mut batch = Vec::with_capacity(records.len());
    for record in records {
        match record.id() {
            RecordId::Block(id) => {
                batch.push(match document.block(id) {
                    Some(block) => Change::Block(block.clone()),
                    None => Change::BlockRemoved { space, id },
                });
                tasks.mirror(document, id, now, &mut batch);
            }
            RecordId::Stroke(id) => batch.push(match document.stroke(id) {
                Some(stroke) => Change::Stroke(stroke.clone()),
                None => Change::StrokeRemoved { space, id },
            }),
            RecordId::TextBox(id) => batch.push(match document.textbox(id) {
                Some(textbox) => Change::TextBox(textbox.clone()),
                None => Change::TextBoxRemoved { space, id },
            }),
            RecordId::Connection(id) => batch.push(match document.connection(id) {
                Some(connection) => Change::Connection(connection.clone()),
                None => Change::ConnectionRemoved { space, id },
            }),
            RecordId::Shape(id) => batch.push(match document.shape(id) {
                Some(shape) => Change::Shape(shape.clone()),
                None => Change::ShapeRemoved { space, id },
            }),
        }
    }
    batch
}

/// Moves the Space's `updated_at` to `now` and adds it to the batch when
/// that changed it.
fn touch(
    spaces: &mut BTreeMap<SpaceId, Space>,
    id: SpaceId,
    now: Timestamp,
    batch: &mut Vec<Change>,
) {
    if let Some(space) = spaces.get_mut(&id) {
        let before = space.updated_at();
        space.touch(now);
        if space.updated_at() != before {
            batch.push(Change::Space(space.clone()));
        }
    }
}

mod ai;
mod ai_folders;
mod ai_home;
mod ai_scope;
mod ai_tagging;
mod board;
mod calendars;
mod capture;
mod companion;
mod details;
mod focus;
mod folder_trash;
mod folders;
mod links;
mod note_links;
mod notes;
mod pdfs;
mod quick;
mod repeats;
mod study;
mod tags;
mod tasks;
mod trial;
mod vault;
mod versions;
pub use versions::VersionCard;

pub(crate) use ai::label_room;
pub use ai::{
    AddedCards, AiNoteError, CanvasEdgeEndSpec, CanvasEdgeSpec, CanvasEdgeUpdate, CanvasLayer,
    CanvasLookPatch, CanvasNodeSpec, CanvasNodeUpdate, CanvasOps, CanvasShapeSpec,
    CanvasShapeUpdate, CanvasSpec, CreatedCanvas, DEFAULT_AI_TAG, InsertAt, LINK_CARD_WIDTH,
    LabelAt, MeasureBox, NOTE_CARD_SIZE, NodeCard, PageEdits, PageOp, Removed, ShapeLabel,
    UpdatedCanvas, label_shape, parse_allowlist_tag, shape_label, shape_labels,
};
pub use ai_folders::{FolderEdit, FolderEditKind, FolderPlace};
pub use ai_home::{AiHome, HomeMove, is_setup_line};
pub use ai_scope::{
    AI_PATH_DEPTH_MAX, ALWAYS_MAX, AiAuthor, AiContext, AiPreference, AiScope, AiTopic,
    INDEX_LINE_MAX, INDEX_TITLE, PREFERENCES_FOLDER, PROJECT_INDEX_MAX, PROJECTS_FOLDER, PathError,
    SKILLS_FOLDER,
};
pub use ai_tagging::AiTagging;

pub use capture::{CaptureFrom, Captured, MoveError, ToTask};
pub use focus::{Blocked, Chime};
pub use folder_trash::TrashedFolder;
pub use folders::AI_FOLDER;
use links::Links;

/// `edit` with each note card it makes or changes titled as its note is
/// now. `None` when that note isn't an active one.
fn titled_cards(edit: Edit, spaces: &BTreeMap<SpaceId, Space>) -> Option<Edit> {
    let title = |target: SpaceId| {
        spaces
            .get(&target)
            .filter(|space| space.is_active())
            .map(link_title)
    };
    Some(match edit {
        Edit::AddCard {
            card,
            origin,
            width,
            height,
            from,
        } => Edit::AddCard {
            card: card.titled(title)?,
            origin,
            width,
            height,
            from,
        },
        Edit::SetCard { id, card } => Edit::SetCard {
            id,
            card: card.titled(title)?,
        },
        edit => edit,
    })
}
pub use note_links::{LinkedFrom, NoteLinkState, StoredNoteLink, link_title};
pub use notes::{
    FIRST_LINE_MAX, NoteFilter, NoteSort, Purged, SCRATCH_TAG, TRASH_RETENTION_DAYS,
    TRASH_RETENTION_MS, TagMatch, first_line,
};
pub use pdfs::{Added, file_title};
pub use quick::{Quick, QuickRefused, QuickTo, code_text};
use repeats::Completions;
pub use study::{CardStatus, CopiedBlocks, GradeStep};
use tags::Tags;
pub use tags::{Refused, Renamed};
use tasks::Tasks;
pub use vault::{KnownTitles, VaultBody, VaultBuild, VaultFile, VaultImported};

#[cfg(test)]
mod ai_home_tests;
#[cfg(test)]
mod ai_scope_tests;
#[cfg(test)]
mod ai_tagging_tests;
#[cfg(test)]
mod board_tests;
#[cfg(test)]
mod callout_tests;
#[cfg(test)]
mod canvas_tests;
#[cfg(test)]
mod capture_tests;
#[cfg(test)]
mod card_tests;
#[cfg(test)]
mod companion_tests;
#[cfg(test)]
mod connection_tests;
#[cfg(test)]
mod edit_tests;
#[cfg(test)]
mod fixture;
#[cfg(test)]
mod focus_tests;
#[cfg(test)]
mod folders_tests;
#[cfg(test)]
mod history_tests;
#[cfg(test)]
mod image_tests;
#[cfg(test)]
mod ink_tests;
#[cfg(test)]
mod note_links_tests;
#[cfg(test)]
mod notes_tests;
#[cfg(test)]
mod pdfs_tests;
#[cfg(test)]
mod plain_tests;
#[cfg(test)]
mod quick_tests;
#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod rich_tests;
#[cfg(test)]
mod shape_tests;
#[cfg(test)]
mod style_tests;
#[cfg(test)]
mod table_tests;
#[cfg(test)]
mod tags_tests;
#[cfg(test)]
mod tasks_tests;
#[cfg(test)]
mod vault_tests;
#[cfg(test)]
mod versions_tests;

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn t(millis: i64) -> Timestamp {
        Timestamp::from_millis(millis)
    }

    fn stored(
        id: SpaceId,
        layout: Layout,
        title: Option<&str>,
        lifecycle: Lifecycle,
        created: i64,
        updated: i64,
    ) -> Space {
        let title = title.map(|text| Title::parse(text).unwrap());
        // A note no one named follows its first line.
        let auto = title.is_none();
        Space::from_stored(
            id,
            layout,
            title,
            lifecycle,
            t(created),
            t(updated),
            None,
            false,
            BTreeSet::new(),
        )
        .unwrap()
        .with_auto_title(auto)
    }

    fn opened(space: Space, at: i64) -> Space {
        Space::from_stored(
            space.id(),
            space.layout(),
            space.title().cloned(),
            space.lifecycle(),
            space.created_at(),
            space.updated_at(),
            Some(t(at)),
            space.is_favorite(),
            space.tags().clone(),
        )
        .unwrap()
        .with_auto_title(space.auto_title())
    }

    fn empty() -> Library<Vec<Vec<Change>>> {
        Library::open(
            Snapshot {
                spaces: vec![],
                ui: UiState::new(Page::Spaces, None),
                open_document: None,
                ..Snapshot::default()
            },
            vec![],
            Timestamp::from_millis(0),
        )
    }

    fn recorded(library: &mut Library<Vec<Vec<Change>>>) -> Vec<Vec<Change>> {
        std::mem::take(&mut *library.sink)
    }

    fn ids<'a>(spaces: impl Iterator<Item = &'a Space>) -> Vec<SpaceId> {
        spaces.map(Space::id).collect()
    }

    #[test]
    fn create_space_opens_an_untitled_space() {
        let mut lib = empty();
        let older = lib.create_space(Layout::Canvas, t(500));
        recorded(&mut lib);

        let id = lib.create_space(Layout::Pages, t(1000));

        assert_ne!(id, older, "each Space gets a new ID");
        assert_eq!(ids(lib.active()), vec![id, older], "newest is listed first");
        assert_eq!(
            *lib.ui(),
            UiState::new(Page::Spaces, Some(id)),
            "new Space is open"
        );
        assert_eq!(
            recorded(&mut lib),
            vec![vec![
                Change::Space(stored(
                    id,
                    Layout::Pages,
                    None,
                    Lifecycle::Active,
                    1000,
                    1000
                )),
                Change::Ui(UiState::new(Page::Spaces, Some(id))),
            ]],
            "records the untitled Pages Space, then the session"
        );
    }

    #[test]
    fn create_space_switches_to_spaces() {
        let mut lib = empty();
        lib.navigate(Page::Tasks);

        let id = lib.create_space(Layout::Canvas, t(7));

        assert_eq!(
            *lib.ui(),
            UiState::new(Page::Spaces, Some(id)),
            "creating from Tasks opens Spaces"
        );
    }

    #[test]
    fn trash_closes_the_open_space_once() {
        let mut lib = empty();
        let id = lib.create_space(Layout::Pages, t(1000));
        recorded(&mut lib);

        lib.trash_space(id, t(2000));

        let trashed = stored(
            id,
            Layout::Pages,
            None,
            Lifecycle::Trashed { at: t(2000) },
            1000,
            2000,
        );
        assert_eq!(
            recorded(&mut lib),
            vec![vec![
                Change::Space(trashed.clone()),
                Change::Ui(UiState::new(Page::Spaces, None)),
            ]],
            "records the trashed Space and the closed session"
        );
        assert_eq!(lib.active().count(), 0, "trashed Space leaves the list");

        lib.trash_space(id, t(3000));

        assert_eq!(
            recorded(&mut lib),
            Vec::<Vec<Change>>::new(),
            "trashing again records nothing"
        );
        assert_eq!(
            lib.space(id),
            Some(&trashed),
            "the first trash time is kept"
        );
    }

    #[test]
    fn trash_of_a_closed_space_keeps_the_session() {
        let mut lib = empty();
        let first = lib.create_space(Layout::Pages, t(1));
        let second = lib.create_space(Layout::Pages, t(2));
        recorded(&mut lib);

        lib.trash_space(first, t(3));

        assert_eq!(
            recorded(&mut lib),
            vec![vec![Change::Space(stored(
                first,
                Layout::Pages,
                None,
                Lifecycle::Trashed { at: t(3) },
                1,
                3
            ))]],
            "only the Space is recorded"
        );
        assert_eq!(
            lib.ui().open_space(),
            Some(second),
            "the open Space stays open"
        );
    }

    #[test]
    fn restore_returns_to_the_list_without_reopening() {
        let mut lib = empty();
        let id = lib.create_space(Layout::Canvas, t(1000));
        lib.trash_space(id, t(2000));
        recorded(&mut lib);

        lib.restore_space(id, t(3000));

        assert_eq!(
            recorded(&mut lib),
            vec![vec![Change::Space(stored(
                id,
                Layout::Canvas,
                None,
                Lifecycle::Active,
                1000,
                3000
            ))]],
            "records only the active Space"
        );
        assert_eq!(ids(lib.active()), vec![id], "listed again");
        assert_eq!(lib.trashed().count(), 0, "gone from the Trash");
        assert_eq!(lib.ui().open_space(), None, "not reopened");

        lib.restore_space(id, t(4000));

        assert_eq!(
            recorded(&mut lib),
            Vec::<Vec<Change>>::new(),
            "restoring an active Space records nothing"
        );
    }

    #[test]
    fn rename_stores_a_trimmed_title_or_none() {
        let mut lib = empty();
        let id = lib.create_space(Layout::Pages, t(1000));
        recorded(&mut lib);

        lib.rename_space(id, "  Notes\n ", t(2000));

        assert_eq!(
            recorded(&mut lib),
            vec![vec![Change::Space(stored(
                id,
                Layout::Pages,
                Some("Notes"),
                Lifecycle::Active,
                1000,
                2000
            ))]],
            "stores the trimmed title"
        );

        lib.rename_space(id, "Notes ", t(2500));

        assert_eq!(
            recorded(&mut lib),
            Vec::<Vec<Change>>::new(),
            "the same title records nothing"
        );

        lib.rename_space(id, "   ", t(3000));

        assert_eq!(
            recorded(&mut lib),
            vec![vec![Change::Space(stored(
                id,
                Layout::Pages,
                None,
                Lifecycle::Active,
                1000,
                3000
            ))]],
            "blank text makes the Space untitled"
        );
    }

    #[test]
    fn rename_ignores_trashed_and_missing_spaces() {
        let mut lib = empty();
        let id = lib.create_space(Layout::Pages, t(1000));
        lib.trash_space(id, t(2000));
        recorded(&mut lib);

        lib.rename_space(id, "Late", t(3000));
        lib.rename_space(SpaceId::from_bytes(&[9; 16]).unwrap(), "Ghost", t(3000));

        assert_eq!(
            recorded(&mut lib),
            Vec::<Vec<Change>>::new(),
            "nothing is recorded"
        );
        assert_eq!(
            lib.space(id).and_then(Space::title),
            None,
            "the trashed Space keeps its title"
        );
    }

    #[test]
    fn rename_never_moves_updated_at_back() {
        let mut lib = empty();
        let id = lib.create_space(Layout::Pages, t(1000));
        recorded(&mut lib);

        lib.rename_space(id, "Clock moved back", t(400));

        assert_eq!(
            recorded(&mut lib),
            vec![vec![Change::Space(stored(
                id,
                Layout::Pages,
                Some("Clock moved back"),
                Lifecycle::Active,
                1000,
                1000
            ))]],
            "updated_at stays at created_at"
        );
    }

    #[test]
    fn open_repairs_a_stale_open_space() {
        let id = SpaceId::from_bytes(&[1; 16]).unwrap();
        let trashed = stored(
            id,
            Layout::Pages,
            None,
            Lifecycle::Trashed { at: t(5) },
            1,
            5,
        );
        let missing = SpaceId::from_bytes(&[2; 16]).unwrap();

        for open_space in [id, missing] {
            let lib = Library::open(
                Snapshot {
                    spaces: vec![trashed.clone()],
                    ui: UiState::new(Page::Tasks, Some(open_space)),
                    open_document: None,
                    ..Snapshot::default()
                },
                vec![],
                Timestamp::from_millis(0),
            );

            assert_eq!(
                *lib.ui(),
                UiState::new(Page::Tasks, None),
                "open Space cleared and page kept"
            );
            assert_eq!(
                *lib.sink,
                vec![vec![Change::Ui(UiState::new(Page::Tasks, None))]],
                "the repair is recorded"
            );
        }
    }

    #[test]
    fn open_keeps_a_valid_session_without_recording() {
        let id = SpaceId::from_bytes(&[1; 16]).unwrap();
        let lib = Library::open(
            Snapshot {
                spaces: vec![stored(
                    id,
                    Layout::Canvas,
                    Some("Board"),
                    Lifecycle::Active,
                    1,
                    1,
                )],
                ui: UiState::new(Page::Focus, Some(id)),
                open_document: None,
                ..Snapshot::default()
            },
            vec![],
            Timestamp::from_millis(0),
        );

        assert_eq!(
            *lib.ui(),
            UiState::new(Page::Focus, Some(id)),
            "session restored"
        );
        assert_eq!(*lib.sink, Vec::<Vec<Change>>::new(), "nothing recorded");
    }

    #[test]
    fn open_space_and_navigate_record_only_real_changes() {
        let mut lib = empty();
        let first = lib.create_space(Layout::Pages, t(1));
        let second = lib.create_space(Layout::Pages, t(2));
        lib.trash_space(second, t(3));
        lib.navigate(Page::Focus);
        recorded(&mut lib);

        lib.open_space(second, t(4));
        lib.navigate(Page::Focus);

        assert_eq!(
            recorded(&mut lib),
            Vec::<Vec<Change>>::new(),
            "a trashed Space and the current page record nothing"
        );

        lib.open_space(first, t(5));

        let first_opened = opened(
            stored(first, Layout::Pages, None, Lifecycle::Active, 1, 1),
            5,
        );
        assert_eq!(
            recorded(&mut lib),
            vec![vec![
                Change::Space(first_opened),
                Change::Ui(UiState::new(Page::Spaces, Some(first)))
            ]],
            "opening notes the time and navigates to Spaces"
        );

        lib.open_space(first, t(5));

        assert_eq!(
            recorded(&mut lib),
            Vec::<Vec<Change>>::new(),
            "opening the open Space in the same millisecond records nothing"
        );

        lib.navigate(Page::Focus);

        assert_eq!(
            recorded(&mut lib),
            vec![vec![Change::Ui(UiState::new(Page::Focus, Some(first)))]],
            "navigating keeps the open Space"
        );
    }

    #[test]
    fn going_back_to_the_tabs_keeps_the_open_space_until_it_is_closed() {
        let mut lib = empty();
        let id = lib.create_space(Layout::Canvas, t(1));
        lib.navigate(Page::Tasks);
        recorded(&mut lib);

        lib.navigate(Page::Spaces);

        assert_eq!(
            recorded(&mut lib),
            vec![vec![Change::Ui(UiState::new(Page::Spaces, Some(id)))]],
            "from another page the open Space comes back"
        );

        lib.navigate(Page::Spaces);
        assert_eq!(recorded(&mut lib), Vec::<Vec<Change>>::new(), "and stays");

        lib.close_space();

        assert_eq!(
            recorded(&mut lib),
            vec![vec![Change::Ui(UiState::new(Page::Spaces, None))]],
            "closing it records the closed session"
        );
    }

    fn inbox() -> Space {
        stored(SpaceId::INBOX, Layout::Pages, None, Lifecycle::Active, 0, 0)
    }

    #[test]
    fn the_inbox_is_never_trashed_renamed_or_listed() {
        let mut lib = Library::open(
            Snapshot {
                spaces: vec![inbox()],
                ui: UiState::new(Page::Spaces, Some(SpaceId::INBOX)),
                ..Snapshot::default()
            },
            vec![],
            t(0),
        );
        let other = lib.create_space(Layout::Pages, t(1));
        lib.open_space(SpaceId::INBOX, t(2));
        recorded(&mut lib);

        lib.trash_space(SpaceId::INBOX, t(10));
        lib.rename_space(SpaceId::INBOX, "Mine", t(20));

        assert_eq!(
            recorded(&mut lib),
            Vec::<Vec<Change>>::new(),
            "neither verb records anything"
        );
        assert_eq!(
            lib.space(SpaceId::INBOX),
            Some(&opened(inbox(), 2)),
            "it is as it was"
        );
        assert_eq!(
            lib.ui().open_space(),
            Some(SpaceId::INBOX),
            "and still open"
        );
        assert_eq!(ids(lib.active()), vec![other], "the list leaves it out");
        assert_eq!(lib.trashed().count(), 0, "and so does the Trash");

        lib.trash_space(other, t(30));

        assert_eq!(
            ids(lib.trashed()),
            vec![other],
            "any other Space still goes to the Trash"
        );
    }

    #[test]
    fn recent_lists_spaces_by_last_use_without_the_inbox_or_the_trash() {
        let space = |n: u8, updated, opened_at: Option<i64>| {
            let space = stored(
                SpaceId::from_bytes(&[n; 16]).unwrap(),
                Layout::Pages,
                None,
                Lifecycle::Active,
                1,
                updated,
            );
            opened_at.map_or(space.clone(), |at| opened(space, at))
        };
        let id = |n: u8| SpaceId::from_bytes(&[n; 16]).unwrap();
        let mut lib = Library::open(
            Snapshot {
                spaces: vec![
                    space(1, 100, None),
                    space(2, 50, Some(300)),
                    space(3, 200, Some(150)),
                    space(4, 400, None),
                    space(5, 200, None),
                    opened(inbox(), 900),
                ],
                ui: UiState::new(Page::Tasks, Some(id(1))),
                ..Snapshot::default()
            },
            vec![],
            t(1000),
        );
        lib.trash_space(id(4), t(1100));

        assert_eq!(
            ids(lib.recent(10).into_iter()),
            vec![id(2), id(5), id(3), id(1)],
            "read at 300, changed at 200 twice with the higher id first, changed at 100; \
             restoring the open Space at launch moved nothing"
        );

        lib.open_space(id(1), t(1200));

        assert_eq!(
            ids(lib.recent(2).into_iter()),
            vec![id(1), id(2)],
            "opening a Space makes it the most recent, and the limit cuts the list"
        );
    }

    #[test]
    fn the_greatest_few_are_picked_without_sorting_the_rest() {
        use std::cell::Cell;
        use std::cmp::Ordering;

        struct Counted<'a>(u32, &'a Cell<usize>);
        impl PartialEq for Counted<'_> {
            fn eq(&self, other: &Self) -> bool {
                self.0 == other.0
            }
        }
        impl Eq for Counted<'_> {}
        impl PartialOrd for Counted<'_> {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }
        impl Ord for Counted<'_> {
            fn cmp(&self, other: &Self) -> Ordering {
                self.1.set(self.1.get() + 1);
                self.0.cmp(&other.0)
            }
        }

        // 10,000 numbers in a scattered order, each once.
        let numbers: Vec<u32> = (0..10_000u32).map(|n| n * 7_919 % 10_000).collect();
        let compared = Cell::new(0);
        let top = greatest(numbers.iter().copied(), 6, |n| Counted(*n, &compared));

        assert_eq!(top, vec![9_999, 9_998, 9_997, 9_996, 9_995, 9_994]);
        assert!(
            compared.get() < 2 * numbers.len(),
            "picking 6 of 10,000 compares each about once, where sorting them takes over \
             100,000 comparisons: {}",
            compared.get()
        );
        assert_eq!(greatest(numbers.iter().copied(), 0, |n| *n), vec![]);
        assert_eq!(greatest([3, 1, 2].into_iter(), 5, |n| *n), vec![3, 2, 1]);
    }

    #[test]
    fn trash_lists_most_recently_trashed_first() {
        let mut lib = empty();
        let a = lib.create_space(Layout::Pages, t(1));
        let b = lib.create_space(Layout::Pages, t(2));
        let c = lib.create_space(Layout::Pages, t(3));
        lib.trash_space(b, t(10));
        lib.trash_space(a, t(20));

        assert_eq!(ids(lib.trashed()), vec![a, b], "most recent trash first");
        assert_eq!(ids(lib.active()), vec![c], "only c is active");
    }
}
